//! Who last changed a run of lines.

use crate::error::{no_file, read_failed, unrepresentable};
use crate::ids::{commit_id, object_id, path_bytes, repo_path, signature, subject};
use crate::limits::BLAME_SPAN_LINES;
use crate::lookup;
use crate::repo::GixRepository;
use gix::diff::blob::Algorithm;
use gix::ObjectId;
use lattice_core::application::ports::git_repository::{BlameSpan, Signature};
use lattice_core::domain::git_review::{CommitId, LineSpan, RepoPath};
use lattice_core::shared::error::Result;
use std::collections::HashMap;

/// Blame of `lines` of `path` as of `at`, following the file through renames.
///
/// A span longer than [`BLAME_SPAN_LINES`] is clipped to its first lines; the
/// spans returned say how far it got. An empty span has no one to blame.
pub(crate) fn blame(
    repo: &GixRepository,
    at: &CommitId,
    path: &RepoPath,
    lines: LineSpan,
) -> Result<Vec<BlameSpan>> {
    let Some(last) = lines.last() else {
        return Ok(Vec::new());
    };
    let first = lines.start();
    let last = last.min(first.saturating_add(BLAME_SPAN_LINES - 1));
    let handle = repo.handle();
    let tip = object_id(at.as_str())?;
    if lookup::entry_at(&handle, tip, path)?.is_none() {
        return Err(no_file(path.as_str()));
    }
    let ranges = gix::blame::BlameRanges::from_one_based_inclusive_range(first..=last)
        .map_err(|err| unrepresentable("The lines to blame", err))?;
    let options = gix::repository::blame_file::Options {
        // The same algorithm as every other diff in a review, not whatever
        // `diff.algorithm` says.
        diff_algorithm: Some(Algorithm::Histogram),
        ranges,
        since: None,
        rewrites: Some(gix::diff::Rewrites::default()),
    };
    let outcome = handle
        .blame_file(path_bytes(path), tip, options)
        .map_err(|err| read_failed("who last changed these lines", err))?;
    let mut who: HashMap<ObjectId, (Signature, String)> = HashMap::new();
    let mut spans = Vec::with_capacity(outcome.entries.len());
    for entry in &outcome.entries {
        if let std::collections::hash_map::Entry::Vacant(e) = who.entry(entry.commit_id) {
            let commit = lookup::commit_by_oid(&handle, entry.commit_id)?;
            let message = commit
                .message_raw()
                .map_err(|err| read_failed("a commit message", err))?;
            let author = commit
                .author()
                .map_err(|err| read_failed("a commit's author", err))?;
            e.insert((signature(author), subject(message)));
        }
        let Some((author, subject)) = who.get(&entry.commit_id) else {
            continue;
        };
        let start = entry
            .start_in_blamed_file
            .checked_add(1)
            .ok_or_else(|| unrepresentable("A blamed line", "its number is out of range"))?;
        spans.push(BlameSpan {
            lines: LineSpan::new(start, entry.len.get())
                .map_err(|err| unrepresentable("A blamed span", err))?,
            commit: commit_id(&entry.commit_id)?,
            author: author.clone(),
            subject: subject.clone(),
            original_path: entry
                .source_file_name
                .as_ref()
                .and_then(|name| repo_path(name.as_ref())),
        });
    }
    Ok(spans)
}
