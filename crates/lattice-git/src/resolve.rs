//! Revisions and history: turning what a person typed into a commit, finding
//! where two commits meet, and walking commits.

use crate::error::{
    ambiguous_revision, bad_revision, history_too_long, no_revision, not_a_commit,
    not_one_revision, read_failed,
};
use crate::ids::{commit_id, message_text, object_id, signature, subject, tree_id};
use crate::limits::HISTORY_SCAN_COMMITS;
use crate::lookup;
use crate::repo::GixRepository;
use gix::revision::walk::{CommitTimeOrder, Sorting};
use gix::ObjectId;
use lattice_core::application::ports::git_repository::{CommitDetail, CommitRange, CommitSummary};
use lattice_core::domain::git_review::{CommitId, RepoPath, RevSpec};
use lattice_core::shared::error::{AppError, Result};

/// The commit a revision names: a ref, a short or full id, `HEAD~2`, a tag
/// (followed to the commit it tags).
pub(crate) fn resolve(repo: &GixRepository, spec: &RevSpec) -> Result<CommitId> {
    let handle = repo.handle();
    let parsed = handle
        .rev_parse(spec.as_str())
        .map_err(|err| revision_error(spec, &err))?;
    // A range (`a..b`) is a pair of revisions, not one.
    let id = parsed
        .single()
        .ok_or_else(|| not_one_revision(spec.as_str()))?;
    let object = id.object().map_err(|err| revision_error(spec, &err))?;
    // A tree or a file is a thing git can name, but not a commit to review.
    if !matches!(object.kind, gix::objs::Kind::Commit | gix::objs::Kind::Tag) {
        return Err(not_a_commit(spec.as_str()));
    }
    let commit = object.peel_to_commit().map_err(|err| {
        if err.is_not_found() {
            no_revision(spec.as_str())
        } else {
            not_a_commit(spec.as_str())
        }
    })?;
    commit_id(&commit.id)
}

/// A revision gix couldn't resolve, as the person should hear it: ambiguous
/// when a short id fits several objects; not found when nothing has that name;
/// invalid when git can't read it as a revision at all; and a failure of the
/// repository itself (a damaged object, a file that can't be read) as that,
/// not as a name that isn't there.
fn revision_error(spec: &RevSpec, err: &gix::Error) -> AppError {
    use gix::revision::spec::parse::Error as Parse;
    match err.downcast_any_ref::<Parse>() {
        Some(Parse::AmbiguousPrefix { .. } | Parse::AmbiguousRefAndObject { .. }) => {
            ambiguous_revision(spec.as_str())
        }
        Some(Parse::MissingReference { .. }) => no_revision(spec.as_str()),
        _ if err.is_not_found() => no_revision(spec.as_str()),
        _ if err.is_validation() => bad_revision(spec.as_str()),
        _ if err.is_corrupted() || err.is_permission_denied() => read_failed("a revision", err),
        _ if err.downcast_any_ref::<std::io::Error>().is_some() => read_failed("a revision", err),
        // Nothing else says what is wrong: the name led nowhere.
        _ => no_revision(spec.as_str()),
    }
}

/// The best common ancestor of two commits, or `None` for unrelated histories.
pub(crate) fn merge_base(
    repo: &GixRepository,
    a: &CommitId,
    b: &CommitId,
) -> Result<Option<CommitId>> {
    let handle = repo.handle();
    let (a, b) = (object_id(a.as_str())?, object_id(b.as_str())?);
    // A missing commit is "no such commit", not "no common ancestor".
    lookup::commit_by_oid(&handle, a)?;
    lookup::commit_by_oid(&handle, b)?;
    handle
        .merge_base(a, b)
        .map_err(|err| read_failed("the repository's history", err))?
        .map(|id| commit_id(&id))
        .transpose()
}

/// Commits reachable from `range.head` and from none of `range.exclude`,
/// newest first. With a `path`, only the commits that changed it: those whose
/// version of the path differs from at least one parent's, so a merge that
/// brought the change in from a side branch counts, and one that is the same
/// as all of its parents doesn't (`git log --full-history -- <path>`). A root
/// commit counts when it has the path. At most [`HISTORY_SCAN_COMMITS`]
/// commits are examined looking for them; more is an error.
pub(crate) fn commits(
    repo: &GixRepository,
    range: &CommitRange,
    path: Option<&RepoPath>,
    limit: usize,
) -> Result<Vec<CommitSummary>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let handle = repo.handle();
    let head = object_id(range.head.as_str())?;
    lookup::commit_by_oid(&handle, head)?;
    let hidden = range
        .exclude
        .iter()
        .map(|id| object_id(id.as_str()))
        .collect::<Result<Vec<_>>>()?;
    let walk = handle
        .rev_walk([head])
        .with_hidden(hidden)
        .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
        .all()
        .map_err(|err| read_failed("the repository's history", err))?;
    let mut found = Vec::new();
    let mut scanned = 0usize;
    for item in walk {
        let info = item.map_err(|err| read_failed("the repository's history", err))?;
        if let Some(path) = path {
            scanned += 1;
            // Looking for a path's commits can mean going through every
            // commit there is; past the bound the search says so, rather
            // than hand back a list that only looks complete.
            if scanned > HISTORY_SCAN_COMMITS {
                return Err(history_too_long(path.as_str(), HISTORY_SCAN_COMMITS));
            }
            let parents: Vec<ObjectId> = info.parent_ids.iter().copied().collect();
            if !touches(&handle, info.id, &parents, path)? {
                continue;
            }
        }
        let commit = info.object().map_err(|err| read_failed("a commit", err))?;
        found.push(summarize(&commit)?);
        if found.len() >= limit {
            break;
        }
    }
    Ok(found)
}

/// One commit in full.
pub(crate) fn commit(repo: &GixRepository, id: &CommitId) -> Result<CommitDetail> {
    let handle = repo.handle();
    let commit = lookup::commit(&handle, id)?;
    let message = commit
        .message_raw()
        .map_err(|err| read_failed("a commit message", err))?;
    let committer = commit
        .committer()
        .map_err(|err| read_failed("a commit's committer", err))?;
    let tree = commit
        .tree_id()
        .map_err(|err| read_failed("a commit's files", err))?;
    Ok(CommitDetail {
        summary: summarize(&commit)?,
        message: message_text(message),
        committer: signature(committer),
        tree: tree_id(&tree)?,
    })
}

fn summarize(commit: &gix::Commit<'_>) -> Result<CommitSummary> {
    let message = commit
        .message_raw()
        .map_err(|err| read_failed("a commit message", err))?;
    let author = commit
        .author()
        .map_err(|err| read_failed("a commit's author", err))?;
    let parents = commit
        .parent_ids()
        .map(|id| commit_id(&id))
        .collect::<Result<Vec<_>>>()?;
    Ok(CommitSummary {
        id: commit_id(&commit.id)?,
        parents,
        subject: subject(message),
        author: signature(author),
    })
}

/// Whether `commit`'s version of `path` differs from at least one of `parents`'
/// (or the commit has no parents and has the path).
fn touches(
    handle: &gix::Repository,
    commit: ObjectId,
    parents: &[ObjectId],
    path: &RepoPath,
) -> Result<bool> {
    let here = lookup::entry_at(handle, commit, path)?;
    if parents.is_empty() {
        return Ok(here.is_some());
    }
    for parent in parents {
        if lookup::entry_at(handle, *parent, path)? != here {
            return Ok(true);
        }
    }
    Ok(false)
}
