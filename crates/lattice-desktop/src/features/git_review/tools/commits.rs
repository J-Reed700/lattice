//! The tools that read the history: the commits in the reviewed range, and
//! one commit with a file's diff in it.

use super::{
    carry_offset, commit_parameters, date_of, history_parameters, offset_of, rows_within, Reply,
    FRAMING_CHARS, REVIEW_HISTORY,
};
use crate::features::git_review::fingerprint::Sources;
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
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Commits `review_history` lists when it is not told how many.
const HISTORY_DEFAULT: u32 = 20;
const HISTORY_MOST: u32 = 100;

/// Files `show_commit` names before it counts the rest, and how many of them
/// it counts lines for, within what time.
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
                    commit.author.name,
                    date_of(commit.author.at),
                    commit.subject,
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

    /// `show_commit`: a commit's message and files, and one file's diff in it.
    pub(super) async fn show_commit(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (commit, path) = self.names.read(&commit_parameters(), arguments, |args| {
            Ok((args.text("commit")?, args.optional_text("path")?))
        })?;
        let spec = RevSpec::parse(&commit)?;
        let path = path.map(|path| RepoPath::parse(&path)).transpose()?;
        let session = Arc::clone(&self.session);
        let named = path.clone();
        let view = blocking(move || commit_view(&session, &spec, named.as_ref())).await?;
        let mut out = format!(
            "Commit {} · {} · {}\n{}\n",
            view.id.short(),
            view.author,
            view.date,
            view.message.trim_end()
        );
        let total = view.files.len();
        out.push_str(&format!(
            "\n{total} {} changed:\n",
            if total == 1 { "file" } else { "files" }
        ));
        for (record, stats) in view.files.iter().take(COMMIT_FILES_LISTED) {
            out.push_str(&commit_file_line(record, *stats));
            out.push('\n');
        }
        if total > COMMIT_FILES_LISTED {
            out.push_str(&format!(
                "[{} more files not shown.]\n",
                total - COMMIT_FILES_LISTED
            ));
        }
        if let (Some(path), Some(diff)) = (&path, &view.diff) {
            let at = |commit: &CommitId| {
                self.names.version(&RevisionFileRef::AtCommit {
                    commit: commit.as_str().to_owned(),
                    path: path.as_str().to_owned(),
                })
            };
            let head = at(&view.id)?;
            let versions = match &view.parent {
                Some(parent) => format!("before {} · after {head}", at(parent)?),
                None => format!("after {head}"),
            };
            out.push_str(&format!("\n{path} in this commit: {versions}\n"));
            let changes: Vec<LineChangeDto> =
                diff.changes.iter().map(LineChangeDto::from).collect();
            let hunks = unified::hunks(&diff.base, &diff.head, &changes);
            if hunks.is_empty() {
                out.push_str("[No text changed in this file.]");
            }
            let budget = room.saturating_sub(out.len() + FRAMING_CHARS);
            let mut used = 0usize;
            for (taken, hunk) in hunks.iter().enumerate() {
                let text = hunk.text();
                if taken > 0 && used + text.len() + 1 > budget {
                    out.push_str(&format!(
                        "[{} more changed blocks not shown.]",
                        hunks.len() - taken
                    ));
                    break;
                }
                out.push_str(&text);
                out.push('\n');
                used += text.len() + 1;
            }
        }
        Ok(Reply::text(out.trim_end().to_owned()))
    }
}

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
}

fn commit_view(
    session: &ReviewSession,
    spec: &RevSpec,
    path: Option<&RepoPath>,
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
            let counted = (at < COMMIT_FILES_COUNTED && started.elapsed() < COMMIT_COUNT_BUDGET)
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
    match (&record.old_path, kind) {
        (Some(old), ChangeKind::Renamed | ChangeKind::Copied) => {
            out.push_str(&format!("{old} → {}", record.path));
        }
        _ => out.push_str(record.path.as_str()),
    }
    if let Some(stats) = stats {
        out.push_str(&format!(" +{} −{}", stats.added, stats.removed));
    }
    out
}
