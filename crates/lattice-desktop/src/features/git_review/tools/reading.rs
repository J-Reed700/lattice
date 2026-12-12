//! The tools that read the change itself: the round's files, a file's diff
//! and a version of a file.
//!
//! Each reads through the service, so what it shows is what the columns show:
//! the same filter rule, the same diff, the same bounds. A bound that cuts a
//! result is said in the result.

use super::{
    carry, carry_offset, diff_parameters, files_parameters, offset_of, rows_within,
    version_parameters, Reply, FRAMING_CHARS, READ_VERSION, REVIEW_DIFF, REVIEW_FILES,
};
use crate::features::git_review::notes::{clipped, one_line, NAME_CHARS};
use crate::features::git_review::prompt::file_line;
use crate::features::git_review::turn::ReviewTurn;
use crate::features::git_review::unified::{self, Hunk, LINE_CHARS};
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto};
use lattice_core::domain::git_review::filter::{Filter, GlobPattern};
use lattice_core::domain::git_review::{
    text_lines, ChangeKind, DiffOptions, Eol, RepoPath, Side, Whitespace,
};
use lattice_core::shared::{AppError, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Lines of one version a single `read_version` call returns at most.
const VERSION_LINES_PER_CALL: usize = 400;

impl ReviewTurn {
    /// `review_files`: the round's files through a kind of change or a path.
    pub(super) async fn review_files(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (status, path) = self.names.read(&files_parameters(), arguments, |args| {
            Ok((args.optional_text("status")?, args.optional_text("path")?))
        })?;
        let filter = filter_for(status.as_deref(), path.as_deref())?;
        let list = self
            .service
            .files(&self.review.id, &self.snapshot.id, &filter)
            .await?;
        let total = list.total;
        let narrowed = filter != Filter::default();
        let shown = list.files.len();
        let heading = format!(
            "{}{} in round {}:",
            if narrowed {
                format!("{shown} of {total} changed files match")
            } else {
                format!(
                    "{total} changed {}",
                    if total == 1 { "file" } else { "files" }
                )
            },
            if list.truncated {
                " (the change set was cut at its limit, so this is not all of it)"
            } else {
                ""
            },
            self.snapshot.sequence,
        );
        if shown == 0 {
            return Ok(Reply::text(format!(
                "No changed file matches. The round changed {total} files; review_files with no \
                 arguments lists them."
            )));
        }
        let start = offset_of(arguments).min(shown);
        let rows: Vec<String> = list.files.iter().skip(start).map(file_line).collect();
        let (body, taken) = rows_within(&rows, room.saturating_sub(FRAMING_CHARS));
        let next = start.saturating_add(taken);
        let mut text = format!("{heading}\n{body}");
        if next < shown {
            text.push_str(&format!("[{} more not shown.]", shown - next));
            return Ok(Reply::cut(
                text,
                REVIEW_FILES,
                carry_offset(arguments, next),
            ));
        }
        text.push_str("[End of the list.]");
        Ok(Reply::text(text))
    }

    /// `review_diff`: what changed in one file, as hunks with both numberings.
    pub(super) async fn review_diff(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (path, start, end, whitespace) =
            self.names.read(&diff_parameters(), arguments, |args| {
                Ok((
                    args.text("path")?,
                    args.quantity("start_line", 0, 0, u32::MAX)?,
                    args.quantity("end_line", 0, 0, u32::MAX)?,
                    args.optional_choice::<super::WhitespaceWord>("whitespace")?,
                ))
            })?;
        let path = RepoPath::parse(&path)?;
        let options = whitespace.map_or_else(DiffOptions::default, |word| DiffOptions {
            whitespace: word.0,
            eol: if word.0 == Whitespace::Exact {
                Eol::Exact
            } else {
                Eol::Normalize
            },
        });
        let diff = self
            .service
            .file_diff(&self.review.id, &self.snapshot.id, &path, options, false)
            .await?;
        let versions = self.versions_text(&diff, &path)?;
        let heading = format!(
            "{}: {versions} · +{} −{}",
            path_line(&path),
            diff.diff.added,
            diff.diff.removed
        );
        if let Some(why) = unreadable(&diff, &path) {
            return Ok(Reply::text(format!("{heading}\n{why}")));
        }
        let (base, head) = (text_of(&diff.base), text_of(&diff.head));
        let hunks = unified::hunks(&base, &head, &diff.diff.changes);
        let first = start.max(1);
        let last = if end == 0 { u32::MAX } else { end };
        let wanted: Vec<&Hunk> = hunks
            .iter()
            .filter(|hunk| hunk.touches_head(first, last))
            .collect();
        if wanted.is_empty() {
            let why = if hunks.is_empty() {
                "No line changed under these options.".to_owned()
            } else {
                let asked = if end == 0 {
                    format!("line {first} on")
                } else {
                    format!("lines {first}–{end}")
                };
                format!(
                    "No change touches {asked} of the head version; the file's changes are at \
                     lines {}–{}.",
                    hunks.first().map_or(0, |hunk| hunk.lo),
                    hunks.last().map_or(0, |hunk| hunk.hi),
                )
            };
            return Ok(Reply::text(format!("{heading}\n{why}")));
        }
        let budget = room.saturating_sub(FRAMING_CHARS + heading.len());
        let mut text = heading;
        let cut = write_hunks(&mut text, &wanted, offset_of(arguments), budget);
        match cut {
            Some(cut) => {
                let next = wanted.get(cut.block).map_or(first, |hunk| hunk.lo);
                if cut.rows == 0 {
                    text.push_str(&format!(
                        "\n[{} more changed blocks not shown.]",
                        wanted.len().saturating_sub(cut.block)
                    ));
                }
                Ok(Reply::cut(
                    text,
                    REVIEW_DIFF,
                    carry_offset(&carry(arguments, "start_line", json!(next)), cut.rows),
                ))
            }
            None => {
                text.push_str("\n[End of the diff.]");
                Ok(Reply::text(text))
            }
        }
    }

    /// `read_version`: numbered lines of one side of a file.
    pub(super) async fn read_version(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (path, side, start, end) =
            self.names.read(&version_parameters(), arguments, |args| {
                Ok((
                    args.text("path")?,
                    args.choice::<super::SideWord>("side")?,
                    args.quantity("start_line", 1, 1, u32::MAX)?,
                    args.quantity("end_line", 0, 0, u32::MAX)?,
                ))
            })?;
        let (side, path) = (side.0, RepoPath::parse(&path)?);
        let diff = self
            .service
            .file_diff(
                &self.review.id,
                &self.snapshot.id,
                &path,
                DiffOptions::default(),
                false,
            )
            .await?;
        let word = side_word(side);
        let version = match side {
            Side::Base => diff.base,
            Side::Head => diff.head,
        }
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "{path} has no {word} version in this review: it was {}.",
                if side == Side::Base {
                    "added"
                } else {
                    "deleted"
                }
            ))
        })?;
        let name = self.version_name(side, &path)?;
        let Some(text) = version.text.as_deref() else {
            return Ok(Reply::text(format!(
                "{name} {} ({word}) has no text to read: {}.",
                path_line(&path),
                no_text(&version)
            )));
        };
        let lines: Vec<&str> = text_lines(text).collect();
        let total = lines.len();
        if total == 0 {
            return Ok(Reply::text(format!(
                "{name} {} ({word}) is empty.",
                path_line(&path)
            )));
        }
        let first = usize::try_from(start).unwrap_or(usize::MAX).max(1);
        if first > total {
            return Err(AppError::InvalidInput(format!(
                "{path} has {total} lines; start_line {first} is past the end."
            )));
        }
        let wanted_last = if end == 0 {
            total
        } else {
            usize::try_from(end).unwrap_or(usize::MAX).min(total)
        };
        if wanted_last < first {
            return Err(AppError::InvalidInput(format!(
                "end_line {end} comes before start_line {first}."
            )));
        }
        let capped_last = wanted_last.min(first.saturating_add(VERSION_LINES_PER_CALL - 1));
        let width = unified::number_width(total);
        let rows: Vec<String> = (first..=capped_last)
            .map(|number| {
                let line = lines.get(number - 1).copied().unwrap_or_default();
                format!("{number:>width$}│ {}", clipped(line, LINE_CHARS))
            })
            .collect();
        let (body, taken) = rows_within(&rows, room.saturating_sub(FRAMING_CHARS));
        let shown_last = first + taken - 1;
        let mut out = format!(
            "{name} {} ({word}) · lines {first}–{shown_last} of {total}\n{body}",
            path_line(&path)
        );
        if shown_last < wanted_last {
            out.push_str(&format!(
                "[Lines {}–{wanted_last} not shown.]",
                shown_last + 1
            ));
            return Ok(Reply::cut(
                out,
                READ_VERSION,
                carry(arguments, "start_line", json!(shown_last + 1)),
            ));
        }
        out.push_str(if shown_last == total {
            "[End of file.]"
        } else {
            "[End of the lines asked for.]"
        });
        Ok(Reply::text(out))
    }

    /// `base [r1] head [r2]`, naming the versions the file has.
    fn versions_text(&self, diff: &FileDiffDto, path: &RepoPath) -> Result<String> {
        let base = diff
            .base
            .as_ref()
            .map(|_| self.version_name(Side::Base, path))
            .transpose()?;
        let head = diff
            .head
            .as_ref()
            .map(|_| self.version_name(Side::Head, path))
            .transpose()?;
        Ok(match (base, head) {
            (Some(base), Some(head)) => format!("base {base} head {head}"),
            (Some(base), None) => format!("base {base} (deleted: it has no head)"),
            (None, Some(head)) => format!("head {head} (added: it has no base)"),
            (None, None) => "no versions".to_owned(),
        })
    }
}

/// A path as a result's heading writes it: one line, whatever the name holds.
pub(super) fn path_line(path: &RepoPath) -> String {
    one_line(path.as_str(), NAME_CHARS)
}

/// Where a run of changed blocks stopped when the room ran out: the block it
/// was in, and how many of that block's rows were written.
pub(super) struct HunkCut {
    pub(super) block: usize,
    pub(super) rows: usize,
}

/// `hunks` written into `out` within `budget` characters, `skip_rows` of the
/// first block's rows being already read. The first block always gets at least
/// a row, so reading on gets somewhere, and one too long for the room is cut
/// at a row and says so; a later block is written whole or left for the call
/// that reads on. `None` when every block is written.
pub(super) fn write_hunks(
    out: &mut String,
    hunks: &[&Hunk],
    skip_rows: usize,
    budget: usize,
) -> Option<HunkCut> {
    let mut used = 0usize;
    for (block, hunk) in hunks.iter().enumerate() {
        let skipped = if block == 0 { skip_rows } else { 0 };
        let rows = hunk.lines.get(skipped..).unwrap_or_default();
        let header = if skipped == 0 {
            hunk.header.clone()
        } else {
            format!("{} (continued)", hunk.header)
        };
        let whole = header.len() + 1 + rows.iter().map(|row| row.len() + 1).sum::<usize>();
        if block > 0 && used + whole > budget {
            return Some(HunkCut { block, rows: 0 });
        }
        out.push('\n');
        out.push_str(&header);
        used += header.len() + 1;
        for (at, row) in rows.iter().enumerate() {
            if block == 0 && at > 0 && used + row.len() + 1 > budget {
                out.push_str(&format!(
                    "\n[{} more rows of this changed block not shown.]",
                    rows.len() - at
                ));
                return Some(HunkCut {
                    block,
                    rows: skipped + at,
                });
            }
            out.push('\n');
            out.push_str(row);
            used += row.len() + 1;
        }
    }
    None
}

/// The filter a call's arguments ask for.
fn filter_for(status: Option<&str>, path: Option<&str>) -> Result<Filter> {
    let statuses = status
        .map(|word| {
            ChangeKind::parse(&word.to_ascii_lowercase())
                .map(|kind| BTreeSet::from([kind]))
                .map_err(|_| {
                    let kinds: Vec<&str> =
                        ChangeKind::ALL.iter().map(|kind| kind.as_str()).collect();
                    AppError::InvalidInput(format!(
                        "`status` must be one of: {}.",
                        kinds.join(", ")
                    ))
                })
        })
        .transpose()?;
    let mut filter = Filter {
        statuses,
        ..Filter::default()
    };
    if let Some(path) = path {
        if path.contains(['*', '?', '[']) {
            filter.include = vec![GlobPattern::parse(path)?];
        } else {
            filter.path_text = Some(path.to_owned());
        }
    }
    filter.validate()?;
    Ok(filter)
}

pub(super) fn side_word(side: Side) -> &'static str {
    match side {
        Side::Base => "base",
        Side::Head => "head",
    }
}

fn text_of(side: &Option<FileSideDto>) -> String {
    side.as_ref()
        .and_then(|side| side.text.clone())
        .unwrap_or_default()
}

/// Why a version has no text, in a few words.
pub(super) fn no_text(side: &FileSideDto) -> String {
    if side.binary {
        format!("it is binary ({})", human_size(side.size))
    } else if side.too_large {
        format!("it is too large to read here ({})", human_size(side.size))
    } else {
        "it is not text".to_owned()
    }
}

/// Why a file has no diff to show, when it has none.
fn unreadable(diff: &FileDiffDto, path: &RepoPath) -> Option<String> {
    let sides = [diff.base.as_ref(), diff.head.as_ref()];
    let side = sides
        .into_iter()
        .flatten()
        .find(|side| side.text.is_none())?;
    let lfs = if side.lfs {
        " It is tracked by Git LFS, so only a pointer is here."
    } else {
        ""
    };
    Some(format!(
        "{path}: {}, so there is no text diff.{lfs}",
        no_text(side)
    ))
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS.get(unit).copied().unwrap_or("GB"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_or_a_path_becomes_a_filter() {
        let filter = filter_for(Some("Renamed"), Some("src/a")).unwrap();
        assert_eq!(filter.statuses, Some(BTreeSet::from([ChangeKind::Renamed])));
        assert_eq!(filter.path_text.as_deref(), Some("src/a"));
        assert!(filter.include.is_empty());

        let glob = filter_for(None, Some("src/**/*.rs")).unwrap();
        assert_eq!(glob.include.len(), 1);
        assert!(glob.path_text.is_none());

        let refused = filter_for(Some("changed"), None).unwrap_err();
        assert!(refused.to_string().contains("type_changed"), "{refused}");
        assert_eq!(filter_for(None, None).unwrap(), Filter::default());
    }

    #[test]
    fn a_size_reads_in_the_unit_it_is_nearest() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}
