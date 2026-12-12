//! `blame_lines`: which commit last changed each stretch of lines.
//!
//! For the head of a comparison that is not a commit (the files on disk, the
//! staged files) the lines the change touched are not committed, which the
//! answer says; the others are blamed in the base commit, at the lines they
//! were before the changes above them moved them. A side the file does not
//! have, and lines past the end of the file, are refused or left out, never
//! blamed in a commit that holds no such file.

use super::reading::{no_text, path_line, side_word};
use super::{blame_parameters, carry, date_of, rows_within, Reply, BLAME_LINES, FRAMING_CHARS};
use crate::features::git_review::errors::file_not_in_round;
use crate::features::git_review::fingerprint::SnapshotFingerprint;
use crate::features::git_review::notes::{one_line, NAME_CHARS};
use crate::features::git_review::references::ReviewNames;
use crate::features::git_review::repository;
use crate::features::git_review::service::blocking;
use crate::features::git_review::session::ReviewSession;
use crate::features::git_review::turn::ReviewTurn;
use lattice_core::application::contracts::git_review::LineChangeDto;
use lattice_core::application::ports::git_repository::{BlameSpan, TreeSource};
use lattice_core::domain::git_review::{
    text_lines, CommitId, DiffOptions, FileChange, HeadKind, LineSpan, RepoPath, Side,
};
use lattice_core::shared::{AppError, Result};
use serde_json::{json, Value};
use std::sync::Arc;

/// Lines `blame_lines` follows in one call, and its default stretch.
const BLAME_LINES_MOST: u32 = 2_000;
const BLAME_LINES_DEFAULT: u32 = 200;

impl ReviewTurn {
    /// `blame_lines`: which commit last changed each stretch of lines.
    pub(super) async fn blame_lines(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (path, start, end, side) = self.names.read(&blame_parameters(), arguments, |args| {
            Ok((
                args.text("path")?,
                args.quantity("start_line", 1, 1, u32::MAX)?,
                args.quantity("end_line", 0, 0, u32::MAX)?,
                args.optional_choice::<super::SideWord>("side")?,
            ))
        })?;
        let path = RepoPath::parse(&path)?;
        let side = side.map_or(Side::Head, |word| word.0);
        let wanted_last = if end == 0 {
            start.saturating_add(BLAME_LINES_DEFAULT - 1)
        } else {
            end
        };
        if wanted_last < start {
            return Err(AppError::InvalidInput(format!(
                "end_line {end} comes before start_line {start}."
            )));
        }
        let capped = wanted_last.min(start.saturating_add(BLAME_LINES_MOST - 1));
        let file = repository::snapshot_file(&self.service.database, &self.snapshot.id, &path)
            .await?
            .ok_or_else(|| file_not_in_round(&path))?;
        // Only a side the file has can be blamed: an added file has no base,
        // and a deleted one no head, whatever commit holds its other life.
        if file.blob_on(side).is_none() {
            return Err(AppError::InvalidInput(format!(
                "{} has no {} version in this review: it was {}. Blame the {} version instead.",
                path_line(&path),
                side_word(side),
                if side == Side::Base {
                    "added"
                } else {
                    "deleted"
                },
                if side == Side::Base { "head" } else { "base" },
            )));
        }
        let basis = self.blame_basis(&file, side).await?;
        // Lines past the end of a head that is not a commit have no base line
        // to be mapped to, so they are cut off before the plan reads them.
        let last = match basis.head_lines {
            Some(lines) if start > lines => {
                return Err(AppError::InvalidInput(format!(
                    "{} has {lines} lines; start_line {start} is past the end.",
                    path_line(&path)
                )));
            }
            Some(lines) => capped.min(lines),
            None => capped,
        };
        let clipped_to = (capped < wanted_last && last == capped).then_some(last);
        let session = Arc::clone(&self.session);
        let Basis { at, changes, .. } = basis;
        let found = blocking(move || {
            blame_spans(&session, &at, &file, side, start, last, changes.as_deref())
        })
        .await?;
        let rows = found
            .iter()
            .map(|span| {
                let version = ReviewNames::in_round(&self.snapshot.id, side, &path);
                let place = self.names.version_lines(&version, span.first, span.last)?;
                Ok(match &span.blame {
                    Some(blame) => format!(
                        "{place} {} {} {} {}",
                        blame.commit.short(),
                        one_line(&blame.author.name, NAME_CHARS),
                        date_of(blame.author.at),
                        one_line(&blame.subject, NAME_CHARS)
                    ),
                    None => format!("{place} uncommitted"),
                })
            })
            .collect::<Result<Vec<String>>>()?;
        if rows.is_empty() {
            return Ok(Reply::text(format!(
                "No blame information for {} lines {start}–{last} ({} version).",
                path_line(&path),
                side_word(side)
            )));
        }
        let (body, taken) = rows_within(&rows, room.saturating_sub(FRAMING_CHARS));
        let mut out = format!(
            "Blame of {} lines {start}–{last} ({} version):\n{body}",
            path_line(&path),
            side_word(side)
        );
        if taken < rows.len() {
            out.push_str(&format!(
                "[{} more stretches not shown.]",
                rows.len() - taken
            ));
        }
        if let Some(last) = clipped_to {
            out.push_str(&format!(
                "[Blame follows at most {BLAME_LINES_MOST} lines at a time; it stopped at line {last}.]"
            ));
        }
        // Reading on starts at the first stretch not shown, or past the lines
        // the limit cut off.
        let read_on = if taken < rows.len() {
            found.get(taken).map(|row| row.first)
        } else {
            clipped_to.map(|last| last.saturating_add(1))
        };
        let out = out.trim_end().to_owned();
        Ok(match read_on {
            Some(from) => Reply::cut(
                out,
                BLAME_LINES,
                carry(arguments, "start_line", json!(from)),
            ),
            None => Reply::text(out),
        })
    }

    /// The commit to blame at and, for a head that is not a commit, the
    /// changes that say which head lines are not committed, and how many
    /// lines the head has.
    async fn blame_basis(&self, file: &FileChange, side: Side) -> Result<Basis> {
        match (side, self.snapshot.head_kind) {
            (Side::Head, HeadKind::Commit) => Ok(Basis {
                at: self.snapshot.head_commit.clone(),
                changes: None,
                head_lines: None,
            }),
            (Side::Base, _) => {
                let base = self.base_commit()?.ok_or_else(|| {
                    AppError::InvalidInput(
                        "This review's base is the empty tree, so the base version has no history to blame."
                            .to_owned(),
                    )
                })?;
                Ok(Basis {
                    at: Some(base),
                    changes: None,
                    head_lines: None,
                })
            }
            (Side::Head, _) => {
                let base = self.base_commit()?;
                let diff = self
                    .service
                    .file_diff(
                        &self.review.id,
                        &self.snapshot.id,
                        &file.path,
                        DiffOptions::EXACT,
                        false,
                    )
                    .await?;
                let head = diff.head.as_ref().ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "{} has no head version in this review: it was deleted.",
                        path_line(&file.path)
                    ))
                })?;
                let text = head.text.as_deref().ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "{} has no text to blame: {}.",
                        path_line(&file.path),
                        no_text(head)
                    ))
                })?;
                let lines = u32::try_from(text_lines(text).count()).unwrap_or(u32::MAX);
                Ok(Basis {
                    at: base,
                    changes: Some(diff.diff.changes),
                    head_lines: Some(lines),
                })
            }
        }
    }

    /// The commit the round's base is, when it is one. A base that is the
    /// staged files has no history to blame; one that is the empty tree has
    /// none either, which is `None`.
    fn base_commit(&self) -> Result<Option<CommitId>> {
        let sources = SnapshotFingerprint::parse(&self.snapshot.fingerprint)
            .ok_or_else(|| {
                AppError::InvalidData("A round's fingerprint is unreadable.".to_owned())
            })?
            .sources();
        match sources.base {
            TreeSource::Commit(commit) => Ok(Some(commit)),
            TreeSource::Empty => Ok(None),
            TreeSource::Index | TreeSource::Worktree { .. } => Err(AppError::InvalidInput(
                "This review starts from the staged files, which have no history to blame. \
                 Neither of its versions is a commit, so there is nothing to follow; \
                 review_history with the file's path lists the commits that touched it."
                    .to_owned(),
            )),
        }
    }
}

/// What `blame_lines` blames in.
struct Basis {
    /// The commit to blame at.
    at: Option<CommitId>,
    /// For a head that is not a commit, its changes against the base.
    changes: Option<Vec<LineChangeDto>>,
    /// For a head that is not a commit, how many lines it has.
    head_lines: Option<u32>,
}

/// A stretch of lines and who last changed it.
struct BlameRow {
    first: u32,
    last: u32,
    /// `None` for lines that are not committed.
    blame: Option<BlameSpan>,
}

/// Blames lines `start..=last` of one side. For a head that is not a commit
/// (`changes` is then the diff against the base), the lines the change added
/// or edited say "uncommitted" and the rest are blamed in the base commit at
/// the lines they were.
fn blame_spans(
    session: &ReviewSession,
    at: &Option<CommitId>,
    file: &FileChange,
    side: Side,
    start: u32,
    last: u32,
    changes: Option<&[LineChangeDto]>,
) -> Result<Vec<BlameRow>> {
    let repository = session.repository();
    // The commit is read at the path the base had, unless the lines are the
    // head's of a commit.
    let path_at = file.path_on(if changes.is_some() || side == Side::Base {
        Side::Base
    } else {
        Side::Head
    });
    let mut rows = Vec::new();
    for stretch in plan(start, last, changes) {
        match stretch {
            Stretch::Uncommitted { first, count } => rows.push(BlameRow {
                first,
                last: first.saturating_add(count).saturating_sub(1),
                blame: None,
            }),
            Stretch::Committed {
                first,
                base_first,
                count,
            } => {
                let Some(commit) = at else {
                    rows.push(BlameRow {
                        first,
                        last: first.saturating_add(count).saturating_sub(1),
                        blame: None,
                    });
                    continue;
                };
                let span = LineSpan::new(base_first, count)?;
                for blame in repository.blame(commit, path_at, span)? {
                    let from = blame.lines.start();
                    let shown_first = first.saturating_add(from.saturating_sub(base_first));
                    let shown_last = shown_first
                        .saturating_add(blame.lines.count())
                        .saturating_sub(1);
                    rows.push(BlameRow {
                        first: shown_first,
                        last: shown_last,
                        blame: Some(blame),
                    });
                }
            }
        }
    }
    rows.sort_by_key(|row| row.first);
    Ok(rows)
}

/// A stretch of consecutive requested lines that read alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stretch {
    /// Lines `first..first+count` of the version asked about, which are
    /// lines `base_first..` of the commit to blame them in.
    Committed {
        first: u32,
        base_first: u32,
        count: u32,
    },
    Uncommitted {
        first: u32,
        count: u32,
    },
}

/// How the requested lines map onto the commit to blame. With no changes
/// they are the commit's own lines. With the changes of a head that is not a
/// commit, a line a change touched is uncommitted and any other is the base
/// line it was before the changes above it moved it.
fn plan(start: u32, last: u32, changes: Option<&[LineChangeDto]>) -> Vec<Stretch> {
    let Some(changes) = changes else {
        return vec![Stretch::Committed {
            first: start,
            base_first: start,
            count: last.saturating_sub(start).saturating_add(1),
        }];
    };
    let mut stretches: Vec<Stretch> = Vec::new();
    for line in start..=last {
        let mut shift: i64 = 0;
        let mut touched = false;
        for change in changes {
            let (from, count) = (change.new.start, change.new.count);
            if line < from {
                continue;
            }
            if line < from.saturating_add(count) {
                touched = true;
                break;
            }
            shift += i64::from(change.old.count) - i64::from(count);
        }
        let mapped = (!touched)
            .then(|| u32::try_from(i64::from(line) + shift).ok())
            .flatten();
        match (mapped, stretches.last_mut()) {
            (None, Some(Stretch::Uncommitted { count, .. })) => *count += 1,
            (None, _) => stretches.push(Stretch::Uncommitted {
                first: line,
                count: 1,
            }),
            (
                Some(base),
                Some(Stretch::Committed {
                    base_first, count, ..
                }),
            ) if base_first.saturating_add(*count) == base => *count += 1,
            (Some(base), _) => stretches.push(Stretch::Committed {
                first: line,
                base_first: base,
                count: 1,
            }),
        }
    }
    stretches
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::application::contracts::git_review::LineSpanDto;

    fn change(old: (u32, u32), new: (u32, u32)) -> LineChangeDto {
        LineChangeDto {
            old: LineSpanDto {
                start: old.0,
                count: old.1,
            },
            new: LineSpanDto {
                start: new.0,
                count: new.1,
            },
            inline: Vec::new(),
        }
    }

    #[test]
    fn the_lines_of_a_commit_are_blamed_as_they_are() {
        assert_eq!(
            plan(10, 24, None),
            [Stretch::Committed {
                first: 10,
                base_first: 10,
                count: 15
            }]
        );
    }

    #[test]
    fn lines_a_change_touched_are_uncommitted_and_the_rest_move_with_the_changes_above() {
        // Two lines became three at 5; the line at 9 was deleted.
        let changes = [change((5, 2), (5, 3)), change((9, 1), (10, 0))];
        assert_eq!(
            plan(3, 12, Some(&changes)),
            [
                Stretch::Committed {
                    first: 3,
                    base_first: 3,
                    count: 2
                },
                Stretch::Uncommitted { first: 5, count: 3 },
                Stretch::Committed {
                    first: 8,
                    base_first: 7,
                    count: 2
                },
                Stretch::Committed {
                    first: 10,
                    base_first: 10,
                    count: 3
                },
            ]
        );
    }
}
