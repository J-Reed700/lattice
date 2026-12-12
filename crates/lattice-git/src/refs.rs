//! Branches, remote branches and tags, and which one is the default.

use crate::error::read_failed;
use crate::ids::{self, commit_id, object_id, subject};
use crate::limits::DIVERGENCE_WALK_COMMITS;
use crate::lookup;
use crate::repo::GixRepository;
use gix::bstr::ByteSlice;
use gix::ObjectId;
use lattice_core::application::ports::git_repository::{RefFilter, RefKind, RefSummary};
use lattice_core::domain::git_review::RefName;
use lattice_core::shared::error::Result;
use std::collections::HashMap;

/// The branch changes are compared against by default: `origin/HEAD`'s target,
/// else `main`, else `master`. A branch that exists only as a remote-tracking
/// ref still counts, so a clone checked out on another branch finds its base.
///
/// Where `origin/HEAD` names a branch the remote-tracking ref comes first: a
/// local branch of that name may be months behind it. `main` and `master` are
/// guesses, and there the local branch is the one the person is working with.
pub(crate) fn default_branch(repo: &GixRepository) -> Result<Option<RefName>> {
    let handle = repo.handle();
    // A ref that can't be read counts as absent: the default branch is a
    // guess to start from, and a damaged ref shouldn't stop a review opening.
    let find = |name: &str| match handle.try_find_reference(name) {
        Ok(found) => found,
        Err(err) => {
            tracing::warn!("couldn't read {name}: {err}");
            None
        }
    };
    let origin_head = find("refs/remotes/origin/HEAD");
    let origin_branch = origin_head
        .as_ref()
        .and_then(|reference| match reference.target() {
            gix::refs::TargetRef::Symbolic(target) => target
                .as_bstr()
                .to_str()
                .ok()
                .and_then(|name| name.strip_prefix("refs/remotes/origin/"))
                .map(str::to_owned),
            gix::refs::TargetRef::Object(_) => None,
        });
    let mut candidates = Vec::new();
    if let Some(branch) = &origin_branch {
        candidates.push(format!("refs/remotes/origin/{branch}"));
        candidates.push(format!("refs/heads/{branch}"));
    }
    for branch in ["main", "master"] {
        candidates.push(format!("refs/heads/{branch}"));
        candidates.push(format!("refs/remotes/origin/{branch}"));
    }
    for candidate in candidates {
        if find(&candidate).is_some() {
            return Ok(RefName::parse(&candidate).ok());
        }
    }
    Ok(None)
}

/// The refs of the requested kinds, newest commit first (ties by name), at
/// most `limit` of them. An empty `kinds` lists every kind. Symbolic refs
/// (`origin/HEAD`) and refs that don't end at a commit are left out.
pub(crate) fn list(
    repo: &GixRepository,
    filter: &RefFilter,
    limit: usize,
) -> Result<Vec<RefSummary>> {
    let handle = repo.handle();
    let query = filter
        .query
        .as_deref()
        .map(|query| query.trim().to_lowercase())
        .filter(|query| !query.is_empty());
    let mut kinds = Vec::new();
    for kind in &filter.kinds {
        if !kinds.contains(kind) {
            kinds.push(*kind);
        }
    }
    if kinds.is_empty() {
        kinds = vec![RefKind::Local, RefKind::Remote, RefKind::Tag];
    }
    let platform = handle
        .references()
        .map_err(|err| read_failed("the repository's refs", err))?;
    // What newest-first needs from each ref is one commit time. Many refs
    // share a commit (tags especially), so each commit is read once; the
    // message, which only the refs that make the cut need, is read after.
    let mut tips: HashMap<ObjectId, Option<(ObjectId, i64)>> = HashMap::new();
    let mut found: Vec<Candidate> = Vec::new();
    for kind in kinds {
        let walk = match kind {
            RefKind::Local => platform.local_branches(),
            RefKind::Remote => platform.remote_branches(),
            RefKind::Tag => platform.tags(),
        }
        .map_err(|err| read_failed("the repository's refs", err))?;
        for item in walk {
            let mut reference = match item {
                Ok(reference) => reference,
                Err(err) => {
                    tracing::warn!("skipping a ref that can't be read: {err}");
                    continue;
                }
            };
            let gix::refs::TargetRef::Object(target) = reference.target() else {
                // Symbolic refs (`origin/HEAD`) are aliases of another entry.
                continue;
            };
            let target = target.to_owned();
            let Some(name) = ids::ref_name(reference.name()) else {
                continue;
            };
            if query
                .as_deref()
                .is_some_and(|query| !name.short().to_lowercase().contains(query))
            {
                continue;
            }
            let tip = match tips.get(&target) {
                Some(tip) => *tip,
                None => {
                    let tip = peel(&mut reference);
                    tips.insert(target, tip);
                    tip
                }
            };
            // A ref that doesn't end at a commit (a tag of a tree) isn't listed.
            let Some((commit, committed_at)) = tip else {
                continue;
            };
            found.push(Candidate {
                name,
                kind,
                commit,
                committed_at,
            });
        }
    }
    found.sort_by(|a, b| {
        b.committed_at
            .cmp(&a.committed_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    found.truncate(limit);
    let mut found = summaries(&handle, found)?;
    if let Some(base) = &filter.compare_with {
        let base = object_id(base.as_str())?;
        for summary in &mut found {
            let tip = object_id(summary.commit.as_str())?;
            let ahead = count_commits(&handle, tip, base)?;
            let behind = count_commits(&handle, base, tip)?;
            // One unknown side makes the pair unknown; half a pair would read
            // as "0 behind".
            if let (Some(ahead), Some(behind)) = (ahead, behind) {
                summary.ahead = Some(ahead);
                summary.behind = Some(behind);
            }
        }
    }
    Ok(found)
}

/// A ref that made it into the candidates: enough to sort by.
struct Candidate {
    name: RefName,
    kind: RefKind,
    commit: ObjectId,
    committed_at: i64,
}

/// The commit a ref ends at, and when it was committed (milliseconds); `None`
/// when it doesn't end at a readable commit.
fn peel(reference: &mut gix::Reference<'_>) -> Option<(ObjectId, i64)> {
    let commit = reference.peel_to_commit().ok()?;
    let committer = commit.committer().ok()?;
    Some((commit.id, ids::millis(committer.seconds())))
}

/// The listed refs, with the subject of the commit each ends at.
fn summaries(handle: &gix::Repository, found: Vec<Candidate>) -> Result<Vec<RefSummary>> {
    let mut summaries = Vec::with_capacity(found.len());
    for candidate in found {
        let commit = lookup::commit_by_oid(handle, candidate.commit)?;
        let Ok(message) = commit.message_raw() else {
            tracing::warn!("skipping {}: its commit can't be read", candidate.name);
            continue;
        };
        summaries.push(RefSummary {
            commit: commit_id(&candidate.commit)?,
            subject: subject(message),
            committed_at: candidate.committed_at,
            name: candidate.name,
            kind: candidate.kind,
            ahead: None,
            behind: None,
        });
    }
    Ok(summaries)
}

/// How many commits are reachable from `tip` and not from `hidden`; `None` when
/// that is past [`DIVERGENCE_WALK_COMMITS`].
fn count_commits(handle: &gix::Repository, tip: ObjectId, hidden: ObjectId) -> Result<Option<u32>> {
    let walk = handle
        .rev_walk([tip])
        .with_hidden([hidden])
        .all()
        .map_err(|err| read_failed("the repository's history", err))?;
    let mut count = 0usize;
    for item in walk {
        item.map_err(|err| read_failed("the repository's history", err))?;
        count += 1;
        if count > DIVERGENCE_WALK_COMMITS {
            return Ok(None);
        }
    }
    Ok(u32::try_from(count).ok())
}
