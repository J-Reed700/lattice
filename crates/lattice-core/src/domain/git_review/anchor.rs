//! Where a discussion is attached, and how it follows the code to a new
//! round (design §7.1).
//!
//! An anchor holds content as well as line numbers: the side's blob, the
//! anchored lines' text and up to three lines of context each way. When a
//! new snapshot is made, `reanchor` moves it with the line map between the
//! old and new versions, or by finding its text, and marks it outdated when
//! the anchored lines themselves changed.
//!
//! The functions here are pure: the caller reads the versions and computes
//! the line map (`TextDiffPort::line_map`, which treats a line whose
//! whitespace changed as another line, since it is not the line the comment is
//! about, but not one whose terminator alone changed), and passes them in.

use super::error::{DomainResult, GitReviewError};
use super::ids::{BlobId, SnapshotId};
use super::lines::{text_lines, LineMap, LineSpan, Side};
use super::path::RepoPath;

/// Lines of context an anchor keeps above and below its lines.
pub const ANCHOR_CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub snapshot_id: SnapshotId,
    pub side: Side,
    pub path: RepoPath,
    /// 1-based, at least one line.
    pub lines: LineSpan,
    /// `None` for an index or worktree version git doesn't keep.
    pub blob: Option<BlobId>,
    /// The anchored lines as they were.
    pub text: Vec<String>,
    /// Up to [`ANCHOR_CONTEXT_LINES`] lines above.
    pub before: Vec<String>,
    /// Up to [`ANCHOR_CONTEXT_LINES`] lines below.
    pub after: Vec<String>,
}

/// Where an anchor landed in a new snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reanchored {
    /// The side's blob is unchanged.
    Same,
    /// The lines survived, at these numbers.
    Moved(LineSpan),
    /// The anchored lines changed; the anchor stays as a quote.
    Outdated { last_seen: LineSpan },
    /// The path left the change set (or was renamed away).
    FileGone,
}

/// A discussion's anchor state as stored and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorStatus {
    Current,
    Moved,
    Outdated,
    FileGone,
}

impl AnchorStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Moved => "moved",
            Self::Outdated => "outdated",
            Self::FileGone => "file_gone",
        }
    }

    pub fn parse(value: &str) -> super::error::DomainResult<Self> {
        match value {
            "current" => Ok(Self::Current),
            "moved" => Ok(Self::Moved),
            "outdated" => Ok(Self::Outdated),
            "file_gone" => Ok(Self::FileGone),
            other => Err(super::error::GitReviewError::UnknownValue {
                kind: "anchor status",
                value: other.to_owned(),
            }),
        }
    }
}

impl Anchor {
    /// Whether the anchor holds together: at least one line, as many lines of
    /// text as the span covers, and no more context than an anchor keeps.
    /// [`capture`] makes only such anchors; this is for ones read back from
    /// storage or built from a forge's position.
    pub fn validate(&self) -> DomainResult<()> {
        if self.lines.is_empty() {
            return Err(invalid_anchor("An anchor needs at least one line."));
        }
        if self.text.len() != index(self.lines.count()) {
            return Err(invalid_anchor(format!(
                "The anchor covers {} lines but quotes {}.",
                self.lines.count(),
                self.text.len()
            )));
        }
        if self.before.len() > ANCHOR_CONTEXT_LINES || self.after.len() > ANCHOR_CONTEXT_LINES {
            return Err(invalid_anchor(format!(
                "An anchor keeps at most {ANCHOR_CONTEXT_LINES} lines of context on each side."
            )));
        }
        Ok(())
    }
}

/// One version of a file in a new snapshot, as an anchor on the same side
/// finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewVersion<'a> {
    /// The path, or the path it was renamed to, left the change set.
    Gone,
    Present {
        /// The path in the new snapshot: the new name after a rename.
        path: &'a RepoPath,
        /// `None` for an index or worktree version git doesn't keep.
        blob: Option<&'a BlobId>,
        /// `None` when the version is binary or too large to read.
        text: Option<&'a str>,
    },
}

/// Makes an anchor on lines `lines` of `text`, the version of `path` on
/// `side` in `snapshot`, with up to [`ANCHOR_CONTEXT_LINES`] lines of context
/// each way (fewer at the file's edges). The span must be at least one line
/// and lie inside the text; lines are counted by `text_lines`.
pub fn capture(
    snapshot: SnapshotId,
    side: Side,
    path: RepoPath,
    lines: LineSpan,
    blob: Option<BlobId>,
    text: &str,
) -> DomainResult<Anchor> {
    if lines.is_empty() {
        return Err(invalid_anchor("Pick at least one line to anchor to."));
    }
    let all: Vec<&str> = text_lines(text).collect();
    if !lines.fits(u32::try_from(all.len()).unwrap_or(u32::MAX)) {
        return Err(invalid_anchor(outside_message(&path, lines, all.len())));
    }
    // 0-based, end exclusive. `fits` made sure both lie inside `all`.
    let first = index(lines.start()).saturating_sub(1);
    let end = first.saturating_add(index(lines.count()));
    let owned = |from: usize, to: usize| -> Vec<String> {
        all.get(from..to.min(all.len()))
            .unwrap_or_default()
            .iter()
            .map(|line| (*line).to_owned())
            .collect()
    };
    Ok(Anchor {
        snapshot_id: snapshot,
        side,
        path,
        lines,
        blob,
        text: owned(first, end),
        before: owned(first.saturating_sub(ANCHOR_CONTEXT_LINES), first),
        after: owned(end, end.saturating_add(ANCHOR_CONTEXT_LINES)),
    })
}

/// Where `anchor` is in `new`, by the rules of design §7.1:
///
/// 1. Both versions' blobs are known and equal: [`Reanchored::Same`].
/// 2. A rename is followed by the caller, which passes the file under its
///    new path ([`apply`] stores it); the rules below run on that version.
/// 3. The path left the change set: [`Reanchored::FileGone`].
/// 4. The old text and the new text are known, with `map` between them:
///    every anchored line maps to a new line, the mapped lines are
///    consecutive and still read as the anchored text, [`Reanchored::Moved`];
///    otherwise [`Reanchored::Outdated`]. `map` must treat whitespace as part
///    of a line (`TextDiffPort::line_map`); the text check turns a map that
///    doesn't into `Outdated` rather than a wrong `Moved`.
/// 5. The old text is unknown: the anchor's own context and text are looked
///    for in the new text, `before ++ text ++ after` first, then `text`
///    alone. A single exact match is `Moved`; none, or more than one, is
///    `Outdated`.
///
/// A new version without text (binary, too large) is `Outdated`, since the
/// lines can't be found in it. `Outdated { last_seen }` is the anchor's own
/// span.
///
/// Every anchor is looked at in every round, whatever its status. An
/// `Outdated` or `FileGone` anchor still holds the version it was made on
/// (that is what is shown as its quote), so `old_text` and `map` are for that
/// version: the file leaving the change set is `FileGone` even for an outdated
/// anchor, and its lines coming back, in place or elsewhere, is `Same` or
/// `Moved` again. While they are still gone it stays `Outdated`, and [`apply`]
/// leaves the anchor as it was.
pub fn reanchor(
    anchor: &Anchor,
    old_text: Option<&str>,
    new: NewVersion<'_>,
    map: Option<&LineMap>,
) -> Reanchored {
    let NewVersion::Present { blob, text, .. } = new else {
        return Reanchored::FileGone;
    };
    if matches!((anchor.blob.as_ref(), blob), (Some(seen), Some(now)) if seen == now) {
        return Reanchored::Same;
    }
    let moved = text.and_then(|text| {
        let new_lines: Vec<&str> = text_lines(text).collect();
        match (old_text, map) {
            (Some(_), Some(map)) => follow_map(anchor, map, &new_lines),
            _ => find_text(anchor, &new_lines),
        }
    });
    moved.map_or(
        Reanchored::Outdated {
            last_seen: anchor.lines,
        },
        Reanchored::Moved,
    )
}

/// The anchor a refresh stores, and its status, after [`reanchor`] gave
/// `outcome` for `new` in `snapshot`.
///
/// `Same` and `Moved` follow the code: the anchor takes the new snapshot,
/// path and blob, and `Moved` reads its lines, text and context again from
/// the new text at the new span. (`Same` keeps the content it has: equal blobs
/// are equal text, so the new version need not be read at all.) They are
/// `Current`, and `Moved` when the span's numbers changed (`Current` when
/// the file changed elsewhere and the lines kept their numbers). `Outdated`
/// and `FileGone` keep the anchor as it was, which is shown as a quote; they
/// are `Outdated` and `FileGone`.
///
/// An outcome the new version can't back (a `Moved` with no text to read
/// the span from, or `Same`/`Moved` for a file that is gone) never changes
/// the anchor: it is kept as `Outdated` or `FileGone`.
pub fn apply(
    anchor: &Anchor,
    outcome: &Reanchored,
    snapshot: &SnapshotId,
    new: NewVersion<'_>,
) -> (Anchor, AnchorStatus) {
    let kept = |status| (anchor.clone(), status);
    match (outcome, new) {
        (Reanchored::Outdated { .. }, _) => kept(AnchorStatus::Outdated),
        (Reanchored::FileGone, _) | (_, NewVersion::Gone) => kept(AnchorStatus::FileGone),
        (Reanchored::Same, NewVersion::Present { path, blob, .. }) => (
            Anchor {
                snapshot_id: snapshot.clone(),
                path: path.clone(),
                blob: blob.cloned(),
                ..anchor.clone()
            },
            AnchorStatus::Current,
        ),
        (Reanchored::Moved(span), NewVersion::Present { path, blob, text }) => text
            .and_then(|text| {
                capture(
                    snapshot.clone(),
                    anchor.side,
                    path.clone(),
                    *span,
                    blob.cloned(),
                    text,
                )
                .ok()
            })
            .map_or_else(
                || kept(AnchorStatus::Outdated),
                |moved| {
                    // The file changed but these lines kept their numbers:
                    // nothing moved, so the reader is not told it did.
                    let status = if moved.lines == anchor.lines {
                        AnchorStatus::Current
                    } else {
                        AnchorStatus::Moved
                    };
                    (moved, status)
                },
            ),
    }
}

/// Rule 4: the span the anchored lines became, if each mapped, the mapped
/// lines are consecutive, and `new_lines` at them reads as the anchored text.
fn follow_map(anchor: &Anchor, map: &LineMap, new_lines: &[&str]) -> Option<LineSpan> {
    let mut old = anchor.lines.iter();
    let first = map.new_line(old.next()?)?;
    let mut expected = first;
    for line in old {
        expected = expected.checked_add(1)?;
        if map.new_line(line)? != expected {
            return None;
        }
    }
    let span = LineSpan::new(first, anchor.lines.count()).ok()?;
    let from = index(first).checked_sub(1)?;
    let lines = new_lines.get(from..from.checked_add(index(span.count()))?)?;
    let unchanged = lines.len() == anchor.text.len()
        && lines
            .iter()
            .zip(&anchor.text)
            .all(|(new, old)| *new == old.as_str());
    unchanged.then_some(span)
}

/// Rule 5: where the anchored text is in `new_lines` when no map is known.
fn find_text(anchor: &Anchor, new_lines: &[&str]) -> Option<LineSpan> {
    if anchor.text.is_empty() {
        return None;
    }
    let count = u32::try_from(anchor.text.len()).ok()?;
    let text: Vec<&str> = anchor.text.iter().map(String::as_str).collect();
    let framed: Vec<&str> = anchor
        .before
        .iter()
        .chain(&anchor.text)
        .chain(&anchor.after)
        .map(String::as_str)
        .collect();
    let first = unique_match(new_lines, &framed)
        .and_then(|at| at.checked_add(anchor.before.len()))
        .or_else(|| unique_match(new_lines, &text))?;
    LineSpan::new(u32::try_from(first.checked_add(1)?).ok()?, count).ok()
}

/// Where `needle` occurs in `haystack`, if it occurs exactly once. Matches
/// that overlap count as separate matches.
fn unique_match(haystack: &[&str], needle: &[&str]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut found = haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle)
        .map(|(at, _)| at);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn index(line: u32) -> usize {
    usize::try_from(line).unwrap_or(usize::MAX)
}

fn invalid_anchor(reason: impl Into<String>) -> GitReviewError {
    GitReviewError::InvalidAnchor(reason.into())
}

/// Why `lines` can't be anchored in a file of `total` lines, for the user (or
/// the model that asked).
fn outside_message(path: &RepoPath, lines: LineSpan, total: usize) -> String {
    let asked = match lines.last() {
        Some(last) if last > lines.start() => format!("lines {}-{}", lines.start(), last),
        _ => format!("line {}", lines.start()),
    };
    match total {
        0 => format!("{path} has no lines, so {asked} can't be anchored."),
        1 => format!("{path} has 1 line, so {asked} can't be anchored."),
        total => format!("{path} has {total} lines, so {asked} can't be anchored."),
    }
}
