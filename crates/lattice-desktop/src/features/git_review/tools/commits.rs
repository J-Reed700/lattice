//! The tools that read the history: the commits in the reviewed range, and
//! one commit with a file's diff in it.

use super::reading::write_hunks;
use super::{
    carry, carry_offset, commit_parameters, date_of, history_parameters, offset_of, rows_within,
    Reply, FRAMING_CHARS, REVIEW_HISTORY, SHOW_COMMIT,
};
use crate::features::git_review::fingerprint::Sources;
use crate::features::git_review::notes::{clipped, one_line, NAME_CHARS};
use crate::features::git_review::service::blocking;
use crate::features::git_review::session::ReviewSession;
use crate::features::git_review::turn::ReviewTurn;
use crate::features::git_review::unified;
use lattice_core::application::contracts::git_review::LineChangeDto;
use lattice_core::application::ports::git_repository::{
    ChangeOptions, CommitRange, FileChangeRecord, ReadLimits, TreeSource,
};
use lattice_core::application::services::tool_handles::RevisionFileRef;
use lattice_core::domain::git_review::{
    ChangeKind, CommitId, DiffOptions, FileChange, LineChange, LineStats, RepoPath, RevSpec,
};
use lattice_core::shared::{AppError, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Commits `review_history` lists when it is not told how many.
const HISTORY_DEFAULT: u32 = 20;
const HISTORY_MOST: u32 = 100;

/// The longest part of a commit's message `show_commit` gives.
const COMMIT_MESSAGE_CHARS: usize = 2_000;

/// Files `show_commit` names in one call, and how many of them it counts lines
/// for, within what time.
const COMMIT_FILES_LISTED: usize = 40;
const COMMIT_FILES_COUNTED: usize = 25;
const COMMIT_COUNT_BUDGET: Duration = Duration::from_secs(2);

impl ReviewTurn {
    /// `review_history`: the commits in the reviewed range, or touching a file.
    pub(super) async fn review_history(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (path, limit) = self.names.read(&history_parameters(), arguments, |args| {
            Ok((
                args.optional_text("path")?,
                args.quantity("limit", HISTORY_DEFAULT, 1, HISTORY_MOST)?,
            ))
        })?;
        let path = path.map(|path| RepoPath::parse(&path)).transpose()?;
        let Some(head) = self.snapshot.head_commit.clone() else {
            return Ok(Reply::text(
                "This repository has no commits yet, so there is no history.",
            ));
        };
        let range = CommitRange {
            head,
            // A file's history is read back as far as it goes; the range is
            // only what a review of commits is about.
            exclude: if path.is_some() {
                Vec::new()
            } else {
                self.snapshot.base_commit.iter().cloned().collect()
            },
        };
        let skip = offset_of(arguments);
        let take = skip.saturating_add(usize::try_from(limit).unwrap_or(usize::MAX));
        let session = Arc::clone(&self.session);
        let named = path.clone();
        let commits =
            blocking(move || session.repository().commits(&range, named.as_ref(), take)).await?;
        let heading = match &path {
            Some(path) => format!("Commits that touched {path}, newest first:"),
            None => "Commits in the reviewed range, newest first:".to_owned(),
        };
        if commits.len() <= skip {
            return Ok(Reply::text(if skip > 0 {
                format!("{heading}\n[End of the history.]")
            } else if path.is_some() {
                format!(
                    "No commit touched {} in the history that is reachable.",
                    path.as_ref().map_or("", RepoPath::as_str)
                )
            } else {
                "No commits lie between the base and the head: this comparison is of files that \
                 are not committed yet. Give a path to read a file's history."
                    .to_owned()
            }));
        }
        let rows: Vec<String> = commits
            .iter()
            .skip(skip)
            .map(|commit| {
                format!(
                    "{} {} {} {}{}",
                    commit.id.short(),
                    one_line(&commit.author.name, NAME_CHARS),
                    date_of(commit.author.at),
                    one_line(&commit.subject, NAME_CHARS),
                    if commit.parents.len() > 1 {
                        " (merge)"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        let (body, taken) = rows_within(&rows, room.saturating_sub(FRAMING_CHARS));
        let next = skip.saturating_add(taken);
        let mut text = format!("{heading}\n{body}");
        // A full page may have more behind it.
        if taken < rows.len() || commits.len() >= take {
            text.push_str("[More commits may follow.]");
            return Ok(Reply::cut(
                text,
                REVIEW_HISTORY,
                carry_offset(arguments, next),
            ));
        }
        text.push_str("[End of the history.]");
        Ok(Reply::text(text))
    }

    /// `show_commit`: a commit's message and files, or one file's diff in it.
    /// Either reads on where it stopped: the files by `offset`, the diff by
    /// the block and the rows of it that were already given.
    pub(super) async fn show_commit(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (commit, path) = self.names.read(&commit_parameters(), arguments, |args| {
            Ok((args.text("commit")?, args.optional_text("path")?))
        })?;
        let spec = RevSpec::parse(&commit)?;
        let path = path.map(|path| RepoPath::parse(&path)).transpose()?;
        let skip = offset_of(arguments);
        let first_block = arguments
            .get(BLOCK)
            .and_then(Value::as_u64)
            .and_then(|block| usize::try_from(block).ok())
            .unwrap_or(0);
        let session = Arc::clone(&self.session);
        let named = path.clone();
        let view = blocking(move || commit_view(&session, &spec, named.as_ref(), skip)).await?;
        let mut out = format!(
            "Commit {} · {} · {}\n",
            view.id.short(),
            one_line(&view.author, NAME_CHARS),
            view.date,
        );
        // The message is said once; a call that reads on carries on from it.
        if skip == 0 && first_block == 0 {
            let message = view.message.trim_end();
            out.push_str(&clipped(message, COMMIT_MESSAGE_CHARS));
            out.push('\n');
            if message.chars().count() > COMMIT_MESSAGE_CHARS {
                out.push_str("[The rest of the message is not shown.]\n");
            }
        }
        let Some((path, diff)) = path.as_ref().zip(view.diff.as_ref()) else {
            return Ok(commit_files(arguments, out, &view, skip, room));
        };
        let at = |commit: &CommitId, path: &RepoPath| {
            self.names.version(&RevisionFileRef::AtCommit {
                commit: commit.as_str().to_owned(),
                path: path.as_str().to_owned(),
            })
        };
        // Each side is named at the path it has in that commit: a renamed file
        // has another path before, and an added or deleted file has one side.
        let after = diff
            .after
            .as_ref()
            .map(|path| at(&view.id, path))
            .transpose()?;
        let before = match (&view.parent, &diff.before) {
            (Some(parent), Some(path)) => Some(at(parent, path)?),
            _ => None,
        };
        let versions = match (before, after) {
            (Some(before), Some(after)) => format!("before {before} · after {after}"),
            (None, Some(after)) => format!("after {after} (added: it has no before)"),
            (Some(before), None) => format!("before {before} (deleted: it has no after)"),
            (None, None) => "no versions".to_owned(),
        };
        // The file as the commit has it: a rename is read at its new path
        // whichever of the two was asked for.
        let named = diff.after.as_ref().or(diff.before.as_ref()).unwrap_or(path);
        out.push_str(&format!(
            "\n{} in this commit: {versions}",
            one_line(named.as_str(), NAME_CHARS)
        ));
        let changes: Vec<LineChangeDto> = diff.changes.iter().map(LineChangeDto::from).collect();
        let hunks = unified::hunks(&diff.base, &diff.head, &changes);
        if hunks.is_empty() {
            out.push_str("\n[No text changed in this file.]");
            return Ok(Reply::text(out));
        }
        let wanted: Vec<&unified::Hunk> = hunks.iter().skip(first_block).collect();
        let budget = room.saturating_sub(out.len() + FRAMING_CHARS);
        match write_hunks(&mut out, &wanted, offset_of(arguments), budget) {
            Some(cut) => {
                if cut.rows == 0 {
                    out.push_str(&format!(
                        "\n[{} more changed blocks not shown.]",
                        wanted.len().saturating_sub(cut.block)
                    ));
                }
                let block = first_block.saturating_add(cut.block);
                Ok(Reply::cut(
                    out.trim_end().to_owned(),
                    SHOW_COMMIT,
                    carry_offset(&carry(arguments, BLOCK, json!(block)), cut.rows),
                ))
            }
            None => Ok(Reply::text(out.trim_end().to_owned())),
        }
    }
}

/// The files of a commit, as many as fit, and where to read on.
fn commit_files(
    arguments: &Value,
    mut out: String,
    view: &CommitView,
    skip: usize,
    room: usize,
) -> Reply {
    let total = view.files.len();
    out.push_str(&format!(
        "\n{total} {} changed:\n",
        if total == 1 { "file" } else { "files" }
    ));
    let rows: Vec<String> = view
        .files
        .iter()
        .skip(skip)
        .take(COMMIT_FILES_LISTED)
        .map(|(record, stats)| commit_file_line(record, *stats))
        .collect();
    let (body, taken) = rows_within(&rows, room.saturating_sub(out.len() + FRAMING_CHARS));
    out.push_str(&body);
    let next = skip.saturating_add(taken);
    if next < total {
        out.push_str(&format!("[{} more files not shown.]", total - next));
        return Reply::cut(out, SHOW_COMMIT, carry_offset(arguments, next));
    }
    Reply::text(out.trim_end().to_owned())
}

/// The argument a call that reads on a commit's diff carries to say which
/// block it starts at.
const BLOCK: &str = "block";

/// A commit read for `show_commit`.
struct CommitView {
    id: CommitId,
    parent: Option<CommitId>,
    author: String,
    date: String,
    message: String,
    /// The files it changed, with their lines when they were counted.
    files: Vec<(FileChangeRecord, Option<LineStats>)>,
    /// The diff of the file asked for.
    diff: Option<CommitDiff>,
}

struct CommitDiff {
    base: String,
    head: String,
    changes: Vec<LineChange>,
    /// The file's path before the commit, when it had one: its old path for a
    /// rename, none for an added file.
    before: Option<RepoPath>,
    /// The file's path in the commit, none for a deleted one.
    after: Option<RepoPath>,
}

/// The commit `spec` names, with its files (the lines of the page starting at
/// `skip` counted) or, for a `path`, that file's diff.
fn commit_view(
    session: &ReviewSession,
    spec: &RevSpec,
    path: Option<&RepoPath>,
    skip: usize,
) -> Result<CommitView> {
    let repository = session.repository();
    let id = repository.resolve(spec)?;
    let detail = repository.commit(&id)?;
    let parent = detail.summary.parents.first().cloned();
    let from = parent.clone().map_or(TreeSource::Empty, TreeSource::Commit);
    let to = TreeSource::Commit(id.clone());
    let changes = repository.changes(&from, &to, &ChangeOptions::default())?;
    let sources = Sources {
        base: from,
        head: to,
    };
    let started = Instant::now();
    let files: Vec<_> = changes
        .files
        .iter()
        .enumerate()
        .map(|(at, record)| {
            // Lines are counted for the page a call lists, and for no page when
            // one file's diff is asked for.
            let listed = path.is_none()
                && at >= skip
                && at - skip < COMMIT_FILES_COUNTED
                && started.elapsed() < COMMIT_COUNT_BUDGET;
            let counted = listed
                .then(|| session.measure(&sources, &file_of(record)).ok().flatten())
                .flatten()
                .and_then(|measured| measured.stats);
            (record.clone(), counted)
        })
        .collect();
    let diff = path
        .map(|path| -> Result<CommitDiff> {
            let record = changes
                .files
                .iter()
                .find(|record| record.path == *path || record.old_path.as_ref() == Some(path))
                .ok_or_else(|| {
                    AppError::NotFound(format!("{path} wasn't changed in that commit."))
                })?;
            let shown = session.file_diff(
                &sources,
                &file_of(record),
                &DiffOptions::default(),
                &ReadLimits::DEFAULT,
            )?;
            for side in [&shown.base, &shown.head].into_iter().flatten() {
                if side.text.is_none() {
                    return Err(AppError::InvalidInput(format!(
                        "{path} has no text to show in that commit: it is {}.",
                        if side.binary { "binary" } else { "too large" }
                    )));
                }
            }
            Ok(CommitDiff {
                before: record.old.as_ref().map(|_| {
                    record
                        .old_path
                        .clone()
                        .unwrap_or_else(|| record.path.clone())
                }),
                after: record.new.as_ref().map(|_| record.path.clone()),
                base: shown
                    .base
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                head: shown
                    .head
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                changes: shown.diff.changes.clone(),
            })
        })
        .transpose()?;
    Ok(CommitView {
        id,
        parent,
        author: detail.summary.author.name.clone(),
        date: date_of(detail.summary.author.at),
        message: detail.message,
        files,
        diff,
    })
}

/// The file a change record describes, with nothing counted yet.
fn file_of(record: &FileChangeRecord) -> FileChange {
    FileChange {
        path: record.path.clone(),
        old_path: record.old_path.clone(),
        status: record.status,
        old: record.old.clone(),
        new: record.new.clone(),
        stats: None,
        whitespace_only: None,
        binary: false,
        generated: None,
        language: None,
    }
}

fn commit_file_line(record: &FileChangeRecord, stats: Option<LineStats>) -> String {
    let kind = record.status.kind();
    let mut out = format!("{} ", kind.letter());
    let named = |path: &RepoPath| one_line(path.as_str(), NAME_CHARS);
    match (&record.old_path, kind) {
        (Some(old), ChangeKind::Renamed | ChangeKind::Copied) => {
            out.push_str(&format!("{} → {}", named(old), named(&record.path)));
        }
        _ => out.push_str(&named(&record.path)),
    }
    if let Some(stats) = stats {
        out.push_str(&format!(" +{} −{}", stats.added, stats.removed));
    }
    out
}
