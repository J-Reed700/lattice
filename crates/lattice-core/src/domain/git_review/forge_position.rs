//! An anchor as a forge's comment position, and back (design §11.5).
//!
//! A forge takes a comment at a line of *its* diff, not at a line of a file:
//! on GitHub the line must be "in the pull request diff", and both forges
//! show three lines of context around each change. So before anything is
//! sent, the anchor is checked against the file's diff and turned into a
//! forge-neutral [`DiffPosition`]: a path and either the whole file or a
//! pair of [`LinePoint`]s. A context line carries both its old and its new
//! number, an added line only its new one, a removed line only its old one.
//! The adapter crate spells that position in each forge's own words; this
//! module knows nothing of either forge.
//!
//! The reverse, [`anchor_lines_from_position`], places a thread imported
//! from a forge.
//!
//! The diff must be the file's exact one (`DiffOptions::EXACT`), base to the
//! change request's head, and the map that diff's own gaps
//! (`TextDiff::line_map`), not the map anchors move by (which counts a line
//! as surviving when only its terminator changed): a diff that ignores
//! whitespace or line endings would show lines as changed or unchanged
//! differently from the forge.

use super::anchor::{Anchor, AnchorStatus};
use super::error::{DomainResult, GitReviewError};
use super::lines::{LineMap, LineSpan, Side, TextDiff};
use super::path::RepoPath;

/// Lines of context both forges show around a change, and so how far from a
/// change a comment can still be placed.
pub const COMMENTABLE_CONTEXT: u32 = 3;

/// What the user is told when the forge can't take a comment at the lines
/// they chose: the lines are outside the diff the forge shows, or changed in
/// a later round.
pub const REANCHOR_OR_FILE_COMMENT: &str = "Re-anchor or post as a file comment";

const FILE_NOT_IN_REQUEST: &str = "This file is no longer part of the change request";

/// One end of a commented range, as a line of the diff.
///
/// `side` is the side the user anchored to. The numbers follow what the line
/// is: both for an unchanged line, `new_line` alone for an added one,
/// `old_line` alone for a removed one. A forge that takes one line number
/// reads an unchanged line's new number, as both forges do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinePoint {
    pub side: Side,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

impl LinePoint {
    /// The line number on `side`, if the line exists there.
    pub const fn line_on(self, side: Side) -> Option<u32> {
        match side {
            Side::Base => self.old_line,
            Side::Head => self.new_line,
        }
    }

    /// An unchanged line: it exists on both sides.
    pub const fn is_context(self) -> bool {
        self.old_line.is_some() && self.new_line.is_some()
    }
}

/// What a comment is attached to within its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionTarget {
    /// The file as a whole.
    File,
    /// A range of lines, first to last, both ends on the same side.
    Lines { start: LinePoint, end: LinePoint },
}

/// Where a comment goes on a forge, with nothing forge-specific in it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffPosition {
    /// The file's path in the change request's head (for a deleted file, the
    /// path it had).
    pub path: RepoPath,
    /// The path before a rename or copy.
    pub old_path: Option<RepoPath>,
    pub target: PositionTarget,
}

impl DiffPosition {
    /// A comment on a whole file.
    pub fn file(path: RepoPath, old_path: Option<RepoPath>) -> Self {
        Self {
            path,
            old_path,
            target: PositionTarget::File,
        }
    }

    /// The lines of the new version this position covers, when it covers
    /// only lines that exist there: the lines a suggested replacement would
    /// replace. `None` for a file comment, for a range with a removed line at
    /// either end, and for a base-side range with a line between its ends:
    /// the position says only that its ends are unchanged lines, not whether
    /// the ones between them are, and where they are not (removed, added, or
    /// replaced one for one) the new lines between the two ends are not the
    /// lines the range covers. Two adjacent unchanged lines have nothing
    /// between them, so they are known.
    pub fn head_lines(&self) -> Option<LineSpan> {
        match self.target {
            PositionTarget::File => None,
            PositionTarget::Lines { start, end } => {
                let (first, last) = (start.new_line?, end.new_line?);
                // On the head side every line of the range is a new line.
                if start.side == Side::Base {
                    let old_gap = start
                        .old_line
                        .zip(end.old_line)
                        .and_then(|(a, b)| b.checked_sub(a));
                    let nothing_between = old_gap.is_some_and(|gap| gap <= 1);
                    if !nothing_between || old_gap != last.checked_sub(first) {
                        return None;
                    }
                }
                LineSpan::lines(first, last).ok()
            }
        }
    }
}

/// Whether a forge shows every line of `span` on `side`: each is in a hunk of
/// `diff` or within `context` lines of one. A span with no line, or one
/// reaching across lines that no hunk shows, is not commentable.
pub fn commentable(diff: &TextDiff, side: Side, span: LineSpan, context: u32) -> bool {
    let Some(last) = span.last() else {
        return false;
    };
    let first = span.start();
    visible_ranges(diff, side, context)
        .into_iter()
        .any(|(from, to)| from <= first && last < to)
}

/// The lines of `side` a forge shows, as half-open ranges, merged where they
/// touch: each change's span on that side with `context` lines on both
/// sides. A change that is empty on this side (a pure insertion seen from
/// the base) still shows the lines around the place it sits.
fn visible_ranges(diff: &TextDiff, side: Side, context: u32) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for change in &diff.changes {
        let span = match side {
            Side::Base => change.old,
            Side::Head => change.new,
        };
        let from = span.start().saturating_sub(context).max(1);
        let to = span.end_exclusive().saturating_add(context);
        if let Some(previous) = ranges.last_mut() {
            if from <= previous.1 {
                previous.1 = previous.1.max(to);
                continue;
            }
        }
        ranges.push((from, to));
    }
    ranges
}

/// The forge-neutral position of `anchor`, which sits in the snapshot whose
/// head is the change request's head.
///
/// `path` and `old_path` are the file's, as the snapshot's change lists it:
/// its path in the head and, if it was renamed, the path it had before. They
/// come from the caller, not from the anchor, because an anchor keeps the
/// path of the version it quotes: a base-side anchor on a renamed file holds
/// the old name, and a forge wants the head's. Refused, with the reason
/// written for the user, when the anchor is outdated or its file is gone,
/// when it names no line, and when a line is outside what the forge shows
/// ([`commentable`] with [`COMMENTABLE_CONTEXT`]).
pub fn position_for_anchor(
    anchor: &Anchor,
    status: AnchorStatus,
    path: &RepoPath,
    old_path: Option<&RepoPath>,
    diff: &TextDiff,
    map: &LineMap,
) -> DomainResult<DiffPosition> {
    match status {
        AnchorStatus::Current | AnchorStatus::Moved => {}
        AnchorStatus::Outdated => {
            return Err(GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.to_owned()));
        }
        AnchorStatus::FileGone => {
            return Err(GitReviewError::Refused(FILE_NOT_IN_REQUEST.to_owned()));
        }
    }
    let span = anchor.lines;
    let Some(last) = span.last() else {
        return Err(GitReviewError::InvalidAnchor(
            "A comment needs at least one line".to_owned(),
        ));
    };
    if !commentable(diff, anchor.side, span, COMMENTABLE_CONTEXT) {
        return Err(GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.to_owned()));
    }
    Ok(DiffPosition {
        path: path.clone(),
        old_path: old_path.cloned(),
        target: PositionTarget::Lines {
            start: point(anchor.side, span.start(), map),
            end: point(anchor.side, last, map),
        },
    })
}

/// The point for `line` of `side`: the map says whether the line also exists
/// on the other side.
fn point(side: Side, line: u32, map: &LineMap) -> LinePoint {
    match side {
        Side::Head => LinePoint {
            side,
            old_line: map.old_line(line),
            new_line: Some(line),
        },
        Side::Base => LinePoint {
            side,
            old_line: Some(line),
            new_line: map.new_line(line),
        },
    }
}

/// The side and lines an imported forge position covers, if it describes
/// lines this diff shows.
///
/// `None` for a file comment, for a range whose ends are on different sides
/// or run backwards, for a point that lacks its side's line number, for a
/// point whose two numbers don't name the same unchanged line, and for lines
/// no hunk shows. The caller places such a thread another way (as a file
/// comment, or outdated with its quote).
pub fn anchor_lines_from_position(
    position: &DiffPosition,
    diff: &TextDiff,
    map: &LineMap,
) -> Option<(Side, LineSpan)> {
    let PositionTarget::Lines { start, end } = position.target else {
        return None;
    };
    if start.side != end.side || !agrees_with(start, map) || !agrees_with(end, map) {
        return None;
    }
    let side = start.side;
    let span = LineSpan::lines(start.line_on(side)?, end.line_on(side)?).ok()?;
    commentable(diff, side, span, COMMENTABLE_CONTEXT).then_some((side, span))
}

/// A point that names both of a line's numbers must name one unchanged line.
fn agrees_with(point: LinePoint, map: &LineMap) -> bool {
    match (point.old_line, point.new_line) {
        (Some(old), Some(new)) => map.new_line(old) == Some(new),
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    }
}

#[cfg(test)]
#[path = "forge_position_tests.rs"]
mod tests;
