//! `blame_lines`: which commit last changed each stretch of lines.
//!
//! For the head of a comparison that is not a commit (the files on disk, the
//! staged files) the lines the change touched are not committed, which the
//! answer says; the others are blamed in the base commit, at the lines they
//! were before the changes above them moved them.

use super::reading::side_word;
use super::{blame_parameters, date_of, rows_within, Reply, FRAMING_CHARS};
use crate::features::git_review::errors::file_not_in_round;
use crate::features::git_review::fingerprint::SnapshotFingerprint;
use crate::features::git_review::references::ReviewNames;
use crate::features::git_review::repository;
use crate::features::git_review::service::blocking;
use crate::features::git_review::session::ReviewSession;
use crate::features::git_review::turn::ReviewTurn;
use lattice_core::application::contracts::git_review::LineChangeDto;
use lattice_core::application::ports::git_repository::{BlameSpan, TreeSource};
use lattice_core::domain::git_review::{
    CommitId, DiffOptions, FileChange, HeadKind, LineSpan, RepoPath, Side,
};
use lattice_core::shared::{AppError, Result};
use serde_json::Value;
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
        let last = wanted_last.min(start.saturating_add(BLAME_LINES_MOST - 1));
        let clipped_to = (last < wanted_last).then_some(last);
        let file = repository::snapshot_file(&self.service.database, &self.snapshot.id, &path)
            .await?
            .ok_or_else(|| file_not_in_round(&path))?;
        let (at, diff) = self.blame_basis(&file, side).await?;
        let session = Arc::clone(&self.session);
        let found =
            blocking(move || blame_spans(&session, &at, &file, side, start, last, diff.as_deref()))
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
                        blame.author.name,
                        date_of(blame.author.at),
                        blame.subject
                    ),
                    None => format!("{place} uncommitted"),
                })
            })
            .collect::<Result<Vec<String>>>()?;
        if rows.is_empty() {
            return Ok(Reply::text(format!(
                "No blame information for {path} lines {start}–{last} ({} version).",
                side_word(side)
            )));
        }
        let (body, taken) = rows_within(&rows, room.saturating_sub(FRAMING_CHARS));
        let mut out = format!(
            "Blame of {path} lines {start}–{last} ({} version):\n{body}",
            side_word(side)
        );
        if taken < rows.len() {
            out.push_str(&format!(
                "[{} more stretches not shown; ask for fewer lines.]",
                rows.len() - taken
            ));
        }
        if let Some(last) = clipped_to {
            out.push_str(&format!(
                "[Blame follows at most {BLAME_LINES_MOST} lines at a time; it stopped at line {last}.]"
            ));
        }
        Ok(Reply::text(out.trim_end().to_owned()))
    }

    /// The commit to blame at and, for a head that is not a commit, the
    /// changes that say which head lines are not committed.
    async fn blame_basis(
        &self,
        file: &FileChange,
        side: Side,
    ) -> Result<(Option<CommitId>, Option<Vec<LineChangeDto>>)> {
        match (side, self.snapshot.head_kind) {
            (Side::Head, HeadKind::Commit) => Ok((self.snapshot.head_commit.clone(), None)),
            (Side::Base, _) => {
                let base = self.base_commit()?.ok_or_else(|| {
                    AppError::InvalidInput(
                        "This review's base is the empty tree, so the base version has no history to blame."
                            .to_owned(),
                    )
                })?;
                Ok((Some(base), None))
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
                Ok((base, Some(diff.diff.changes)))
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
                 Blame the head version of a file instead."
                    .to_owned(),
            )),
        }
    }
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
