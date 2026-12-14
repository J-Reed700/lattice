//! Where an imported thread sits in the review's latest round (design §11.5,
//! §11.6).
//!
//! A host places a thread on a commit, at lines of that commit's diff. The
//! round shows the change request at its head, so a thread made on the head
//! is placed where the host says (the domain checks it is a line the diff
//! shows), and one made on an older commit is re-anchored from that commit's
//! version of the file to the round's, by the same rules as a refresh moves a
//! discussion (§7.1). When the host says a thread is outdated, that wins: it
//! stays as a quote of the lines it was made on, whatever the round holds.
//!
//! A thread can always be placed somewhere: what a host sends is untrusted
//! and a file may be unreadable, so the last resort is a quote that is blank
//! (an outdated discussion with no lines to show), not a failed import.
//!
//! What it reads comes through [`Reader`], so the placing is tested without a
//! repository or a host.

use crate::features::git_review::diff_cache::FileDiff;
use crate::features::git_review::fingerprint::Sources;
use crate::features::git_review::session::ReviewSession;
use lattice_core::application::ports::forge::ForgeThread;
use lattice_core::application::ports::git_repository::{FileText, ReadLimits};
use lattice_core::domain::git_review::anchor::{self, NewVersion};
use lattice_core::domain::git_review::forge_position::{
    anchor_lines_from_position, DiffPosition, PositionTarget,
};
use lattice_core::domain::git_review::{
    capture, line_count, Anchor, AnchorStatus, CommitId, DiffOptions, FileChange, LineMap,
    LineSpan, RepoPath, Side, SnapshotId,
};
use std::sync::Arc;

/// What placing reads.
pub trait Reader {
    /// The round's file with both versions read and the exact diff between
    /// them; `None` when they can't be read.
    fn round_file(&self, file: &FileChange) -> Option<Arc<FileDiff>>;

    /// `path` as it was at `commit`.
    fn at_commit(&self, commit: &CommitId, path: &RepoPath) -> Option<FileText>;

    /// For each line of `old`, the line of `new` it became, if it survived.
    fn line_map(&self, old: &str, new: &str) -> LineMap;
}

/// The round the threads are placed in.
#[derive(Debug, Clone, Copy)]
pub struct Round<'a> {
    pub snapshot: &'a SnapshotId,
    /// The commit the round's head is.
    pub head: Option<&'a CommitId>,
    pub files: &'a [FileChange],
}

/// Where a thread sits, and whether its lines are still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub anchor: Anchor,
    pub status: AnchorStatus,
}

/// Reads through the review's session: the round's files as the session
/// serves them, and a commit's file from the repository or the host.
pub struct SessionReader<'a> {
    pub session: &'a ReviewSession,
    pub sources: &'a Sources,
}

impl Reader for SessionReader<'_> {
    fn round_file(&self, file: &FileChange) -> Option<Arc<FileDiff>> {
        self.session
            .file_diff(
                self.sources,
                file,
                &DiffOptions::EXACT,
                &ReadLimits::DEFAULT,
            )
            .ok()
    }

    fn at_commit(&self, commit: &CommitId, path: &RepoPath) -> Option<FileText> {
        self.session
            .file_at(commit, path, &ReadLimits::DEFAULT)
            .ok()
            .flatten()
            .map(|(text, _)| text)
    }

    fn line_map(&self, old: &str, new: &str) -> LineMap {
        self.session.line_map(old, new)
    }
}

/// Places `thread` in `round`.
pub fn place(thread: &ForgeThread, round: &Round<'_>, reader: &dyn Reader) -> Placed {
    let position = &thread.position;
    let file = file_for(round.files, &position.path).or_else(|| {
        position
            .old_path
            .as_ref()
            .and_then(|old| file_for(round.files, old))
    });
    let wanted = lines_of(position);
    let Some(file) = file else {
        return gone(thread, round, reader, wanted);
    };
    if thread.outdated {
        return outdated(thread, round, reader, Some(file), wanted);
    }
    match wanted {
        None => file_comment(round, reader, file),
        Some((side, span)) if made_on_head(thread, round) => {
            on_head(thread, round, reader, file, side, span)
        }
        Some((side, span)) => from_older_commit(thread, round, reader, file, side, span),
    }
}

/// The round's file a path names: the file as it is now, or the name it had.
fn file_for<'a>(files: &'a [FileChange], path: &RepoPath) -> Option<&'a FileChange> {
    files.iter().find(|file| &file.path == path).or_else(|| {
        files
            .iter()
            .find(|file| file.old_path.as_ref() == Some(path))
    })
}

/// The side and lines a position names, when it names lines.
fn lines_of(position: &DiffPosition) -> Option<(Side, LineSpan)> {
    let PositionTarget::Lines { start, end } = position.target else {
        return None;
    };
    let side = start.side;
    let span = LineSpan::lines(start.line_on(side)?, end.line_on(side)?).ok()?;
    Some((side, span))
}

/// Whether the host made the thread on the commit the round shows. A host
/// that doesn't say which commit means the head.
fn made_on_head(thread: &ForgeThread, round: &Round<'_>) -> bool {
    match (thread.commit.as_ref(), round.head) {
        (None, _) => true,
        (Some(made), Some(head)) => made == head,
        (Some(_), None) => false,
    }
}

/// The commit whose version of the file the thread's lines are of.
fn commit_of<'a>(thread: &'a ForgeThread, round: &Round<'a>) -> Option<&'a CommitId> {
    thread.commit.as_ref().or(round.head)
}

/// A discussion that quotes no lines: the lines are there on the host, and
/// here only their place.
fn blank(round: &Round<'_>, side: Side, path: &RepoPath, span: LineSpan) -> Anchor {
    Anchor {
        snapshot_id: round.snapshot.clone(),
        side,
        path: path.clone(),
        lines: span,
        blob: None,
        text: vec![String::new(); usize::try_from(span.count()).unwrap_or(0)],
        before: Vec::new(),
        after: Vec::new(),
    }
}

/// The lines `span` of `version`, quoted; blank when the version has no text
/// or the lines aren't in it.
fn quoted(
    round: &Round<'_>,
    side: Side,
    path: &RepoPath,
    span: LineSpan,
    version: Option<&FileText>,
) -> Anchor {
    version
        .and_then(|version| version.text.as_deref().map(|text| (version, text)))
        .and_then(|(version, text)| {
            capture(
                round.snapshot.clone(),
                side,
                path.clone(),
                span,
                Some(version.id.clone()),
                text,
            )
            .ok()
        })
        .unwrap_or_else(|| blank(round, side, path, span))
}

/// The file is not in the round any more: the thread keeps what it quoted.
fn gone(
    thread: &ForgeThread,
    round: &Round<'_>,
    reader: &dyn Reader,
    wanted: Option<(Side, LineSpan)>,
) -> Placed {
    let (side, span) = wanted.unwrap_or((Side::Head, LineSpan::FIRST_LINE));
    let path = &thread.position.path;
    let version = commit_of(thread, round).and_then(|commit| reader.at_commit(commit, path));
    Placed {
        anchor: quoted(round, side, path, span, version.as_ref()),
        status: AnchorStatus::FileGone,
    }
}

/// The host says the lines changed since: a quote of what was commented on.
fn outdated(
    thread: &ForgeThread,
    round: &Round<'_>,
    reader: &dyn Reader,
    file: Option<&FileChange>,
    wanted: Option<(Side, LineSpan)>,
) -> Placed {
    let (side, span) = wanted.unwrap_or((Side::Head, LineSpan::FIRST_LINE));
    let path = file.map_or(&thread.position.path, |file| file.path_on(side));
    let version =
        commit_of(thread, round).and_then(|commit| reader.at_commit(commit, &thread.position.path));
    Placed {
        anchor: quoted(round, side, path, span, version.as_ref()),
        status: AnchorStatus::Outdated,
    }
}

/// A comment on a whole file sits at the file's first line.
fn file_comment(round: &Round<'_>, reader: &dyn Reader, file: &FileChange) -> Placed {
    let side = if file.new.is_some() {
        Side::Head
    } else {
        Side::Base
    };
    let path = file.path_on(side);
    let version = reader.round_file(file).and_then(|read| match side {
        Side::Head => read.head.clone(),
        Side::Base => read.base.clone(),
    });
    Placed {
        anchor: quoted(round, side, path, LineSpan::FIRST_LINE, version.as_ref()),
        status: AnchorStatus::Current,
    }
}

/// A thread made on the round's head, at lines of its diff.
fn on_head(
    thread: &ForgeThread,
    round: &Round<'_>,
    reader: &dyn Reader,
    file: &FileChange,
    side: Side,
    span: LineSpan,
) -> Placed {
    let Some(read) = reader.round_file(file) else {
        return outdated(thread, round, reader, Some(file), Some((side, span)));
    };
    let version = |side: Side| match side {
        Side::Base => read.base.as_ref(),
        Side::Head => read.head.as_ref(),
    };
    let lines = |side: Side| {
        version(side)
            .and_then(|version| version.text.as_deref())
            .map_or(0, line_count)
    };
    let verified = read
        .diff
        .line_map(lines(Side::Base), lines(Side::Head))
        .ok()
        .and_then(|map| anchor_lines_from_position(&thread.position, &read.diff, &map));
    // The host made the thread on this commit, so its numbers are this
    // round's. A span the diff check doesn't vouch for is still taken when it
    // lies in the file: the check is stricter than the host.
    let (side, span) = match verified {
        Some((side, span)) => (side, span),
        None if span.fits(lines(side)) => (side, span),
        None => return outdated(thread, round, reader, Some(file), Some((side, span))),
    };
    let path = file.path_on(side);
    let blob = file.blob_on(side).map(|blob| blob.id.clone());
    let anchor = version(side)
        .and_then(|version| version.text.as_deref())
        .and_then(|text| {
            capture(round.snapshot.clone(), side, path.clone(), span, blob, text).ok()
        });
    match anchor {
        Some(anchor) => Placed {
            anchor,
            status: AnchorStatus::Current,
        },
        None => outdated(thread, round, reader, Some(file), Some((side, span))),
    }
}

/// A thread made on an earlier commit, moved to the round the way a refresh
/// moves a discussion.
fn from_older_commit(
    thread: &ForgeThread,
    round: &Round<'_>,
    reader: &dyn Reader,
    file: &FileChange,
    side: Side,
    span: LineSpan,
) -> Placed {
    let position = &thread.position;
    let Some(commit) = commit_of(thread, round) else {
        return outdated(thread, round, reader, Some(file), Some((side, span)));
    };
    let old = reader.at_commit(commit, &position.path).or_else(|| {
        position
            .old_path
            .as_ref()
            .and_then(|old| reader.at_commit(commit, old))
    });
    let Some((old, old_text)) = old
        .as_ref()
        .and_then(|old| old.text.as_deref().map(|text| (old, text)))
    else {
        return outdated(thread, round, reader, Some(file), Some((side, span)));
    };
    let Ok(made) = capture(
        round.snapshot.clone(),
        side,
        position.path.clone(),
        span,
        Some(old.id.clone()),
        old_text,
    ) else {
        return outdated(thread, round, reader, Some(file), Some((side, span)));
    };
    let read = reader.round_file(file);
    let new_text = read
        .as_ref()
        .and_then(|read| match side {
            Side::Base => read.base.as_ref(),
            Side::Head => read.head.as_ref(),
        })
        .and_then(|version| version.text.as_deref());
    let blob = file.blob_on(side).map(|blob| &blob.id);
    let new = if blob.is_some() {
        NewVersion::Present {
            path: file.path_on(side),
            blob,
            text: new_text,
        }
    } else {
        NewVersion::Gone
    };
    let map = new_text.map(|new_text| reader.line_map(old_text, new_text));
    let outcome = anchor::reanchor(&made, Some(old_text), new, map.as_ref());
    let (anchor, status) = anchor::apply(&made, &outcome, round.snapshot, new);
    Placed { anchor, status }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::domain::git_review::forge_position::LinePoint;

    #[test]
    fn imported_multiline_span_past_two_hundred_lines_preserves_its_exact_extent() {
        let position = DiffPosition {
            path: RepoPath::parse("src/big.rs").unwrap(),
            old_path: None,
            target: PositionTarget::Lines {
                start: LinePoint {
                    side: Side::Head,
                    old_line: None,
                    new_line: Some(10),
                },
                end: LinePoint {
                    side: Side::Head,
                    old_line: None,
                    new_line: Some(359),
                },
            },
        };
        let (side, span) = lines_of(&position).expect("valid line span");
        assert_eq!(side, Side::Head);
        assert_eq!((span.start(), span.count()), (10, 350));
    }
}
