//! Code threads and the conversation, both read from a merge request's
//! discussions.
//!
//! GitLab files everything said on a merge request under discussions: a
//! thread on code is a discussion whose first note has a `position`; a
//! comment on the request as a whole is a note with none; and what GitLab
//! itself records (a push, an approval, a state change) is a `system` note.
//! One fetch serves both views, and each keeps what it needs.

use lattice_core::application::ports::forge::{
    Fetched, ForgeComment, ForgeThread, ForgeThreadId, Listing, TimelineItem, Validators,
};
use lattice_core::domain::git_review::forge::{ChangeRequestState, ReviewerVerdict};
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, LineSpan, RepoPath, Side};
use lattice_core::shared::error::Result;

use super::wire::{author, Discussion, Note, NotePosition, RangeEnd};
use super::{GitlabForge, DIGEST};
use crate::client::Pages;
use crate::common::{digest_of, millis, pushes, same_host, sort_timeline, PER_PAGE};
use crate::positions::{split_suggestion_spanned, ParsedSuggestion};

/// Pages of 100 discussions read of a merge request. They come oldest first,
/// so a merge request with more has its newest cut: it is marked truncated.
const DISCUSSION_PAGES: u32 = 50;

impl GitlabForge {
    pub(super) async fn read_threads(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<Listing<ForgeThread>>> {
        let discussions = self.fetch_discussions(cr).await?;
        let threads = Listing {
            items: threads_of(&discussions.items, &self.mr_url(cr)),
            truncated: discussions.more,
        };
        // Discussions have no ETag this adapter relies on, so the mapped
        // threads are compared by what is in them.
        let digest = digest_of(&threads);
        if seen.get(DIGEST) == Some(digest.as_str()) {
            return Ok(Fetched::NotModified);
        }
        Ok(Fetched::Fresh(
            threads,
            Validators::new().with(DIGEST, digest),
        ))
    }

    pub(super) async fn read_timeline(
        &self,
        cr: &ChangeRequestRef,
    ) -> Result<Listing<TimelineItem>> {
        let discussions = self.fetch_discussions(cr).await?;
        let commits = self.list_commits(cr).await?;
        let mut items = timeline_of(&discussions.items, &self.mr_url(cr));
        items.extend(pushes(&commits.items));
        sort_timeline(&mut items);
        Ok(Listing {
            items,
            truncated: discussions.more || commits.truncated,
        })
    }

    async fn fetch_discussions(&self, cr: &ChangeRequestRef) -> Result<Pages<Discussion>> {
        same_host(self.client.host(), cr)?;
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &[
                "projects",
                cr.project.as_str(),
                "merge_requests",
                &number,
                "discussions",
            ],
            &[("per_page", PER_PAGE)],
        )?;
        self.client
            .get_pages::<Discussion>(url, DISCUSSION_PAGES)
            .await
    }
}

/// Where a note can be seen on the merge request's page.
pub(super) fn note_url(mr_url: &str, note_id: u64) -> String {
    format!("{mr_url}#note_{note_id}")
}

// --- Threads ----------------------------------------------------------------

/// A discussion that is a thread on code: it is not a note standing alone,
/// and its first note is a person's, placed in the diff.
fn is_code_thread(discussion: &Discussion) -> bool {
    !discussion.individual_note
        && discussion
            .notes
            .first()
            .is_some_and(|first| !first.system && first.position.is_some())
}

pub(super) fn threads_of(discussions: &[Discussion], mr_url: &str) -> Vec<ForgeThread> {
    discussions
        .iter()
        .filter_map(|discussion| thread_from(discussion, mr_url))
        .collect()
}

/// A discussion as a code thread, or `None` when it isn't one or has nothing
/// Lattice can place (a path that isn't a repository path).
fn thread_from(discussion: &Discussion, mr_url: &str) -> Option<ForgeThread> {
    if !is_code_thread(discussion) {
        return None;
    }
    let first = discussion.notes.first()?;
    let Some((position, commit)) = first.position.as_ref().and_then(position_of) else {
        tracing::debug!("a code thread was left out: its file path can't be used");
        return None;
    };
    // System notes inside a thread (a thread resolved, say) aren't remarks.
    let comments: Vec<ForgeComment> = discussion
        .notes
        .iter()
        .filter(|note| !note.system)
        .map(|note| comment_from(note, Some(&position), mr_url))
        .collect();
    Some(ForgeThread {
        id: ForgeThreadId::new(discussion.id.clone()),
        url: Some(note_url(mr_url, first.id)),
        position,
        commit,
        resolved: is_resolved(&discussion.notes),
        // GitLab states no outdated flag; the domain places a thread whose
        // commit isn't the head by re-anchoring it.
        outdated: false,
        comments,
    })
}

/// A thread is resolved when it can be (some note is resolvable) and every
/// resolvable note is. A thread nobody can resolve is never resolved.
pub(super) fn is_resolved(notes: &[Note]) -> bool {
    let mut any = false;
    for note in notes.iter().filter(|note| note.resolvable) {
        if !note.resolved {
            return false;
        }
        any = true;
    }
    any
}

/// A note as a comment. `thread` is the position of the thread it is in, when
/// there is one: it says whether a suggestion in the note reaches lines the
/// thread doesn't.
pub(super) fn comment_from(
    note: &Note,
    thread: Option<&DiffPosition>,
    mr_url: &str,
) -> ForgeComment {
    let (body, found) = split_suggestion_spanned(note.body.as_deref().unwrap_or_default());
    let suggestion_span = found
        .as_ref()
        .and_then(|found| suggestion_span(found, note.position.as_ref(), thread));
    ForgeComment {
        id: note.id.to_string(),
        author: author(note.author.as_ref()),
        body,
        suggestion: found.map(|found| found.lines),
        suggestion_span,
        created_at: millis(note.created_at.as_deref()),
        updated_at: millis(note.updated_at.as_deref().or(note.created_at.as_deref())),
        url: Some(note_url(mr_url, note.id)),
    }
}

/// The lines a suggestion replaces when they are not the thread's own.
///
/// GitLab's fence `suggestion:-N+M` on a comment at line L replaces lines
/// `L-N ..= L+M` of the new version, and L is the last line the comment is on.
/// So a suggestion can reach above and below the thread, which a thread's
/// position (the lines commented) doesn't show; the span is kept with the
/// comment. `None` when it is exactly the thread's lines, and when the comment
/// is not on lines of the new version (a suggestion there replaces nothing),
/// or the fence names lines that don't exist.
fn suggestion_span(
    found: &ParsedSuggestion,
    note: Option<&NotePosition>,
    thread: Option<&DiffPosition>,
) -> Option<LineSpan> {
    let thread_lines = thread.and_then(DiffPosition::head_lines);
    let line = note
        .and_then(last_new_line)
        .or_else(|| thread_lines.and_then(LineSpan::last))?;
    let first = line.checked_sub(found.above).filter(|first| *first >= 1)?;
    let span = LineSpan::lines(first, line.checked_add(found.below)?).ok()?;
    (Some(span) != thread_lines).then_some(span)
}

/// The last line of the new version a note is on.
fn last_new_line(position: &NotePosition) -> Option<u32> {
    position
        .line_range
        .as_ref()
        .and_then(|range| range.end.as_ref())
        .and_then(|end| end.new_line)
        .or(position.new_line)
}

/// A note's position as a domain position, with the commit it was made on.
/// `None` when the file's path can't be used.
///
/// The path is the new one; the old one is kept only when the file was
/// renamed. A `file` or `image` position is the file as a whole. A text
/// position is its `line_range` when GitLab sent one (a thread over several
/// lines), else its single line, with the numbers as sent: GitLab sends both
/// for an unchanged line, `new_line` for an added one and `old_line` for a
/// removed one.
pub(super) fn position_of(position: &NotePosition) -> Option<(DiffPosition, Option<CommitId>)> {
    let new_name = named(&position.new_path);
    let old_name = named(&position.old_path);
    let path = RepoPath::parse(new_name.or(old_name)?).ok()?;
    let old_path = old_name
        .filter(|old| *old != path.as_str())
        .and_then(|old| RepoPath::parse(old).ok());
    let commit = position
        .head_sha
        .as_deref()
        .and_then(|sha| CommitId::parse(sha).ok());
    Some((
        DiffPosition {
            path,
            old_path,
            target: target_of(position),
        },
        commit,
    ))
}

/// A path GitLab sent, unless it sent it empty.
fn named(path: &Option<String>) -> Option<&str> {
    path.as_deref().filter(|path| !path.is_empty())
}

fn target_of(position: &NotePosition) -> PositionTarget {
    if matches!(position.position_type.as_deref(), Some("file" | "image")) {
        return PositionTarget::File;
    }
    if let Some(range) = &position.line_range {
        let start = range.start.as_ref().and_then(range_point);
        let end = range.end.as_ref().and_then(range_point);
        if let (Some(start), Some(end)) = (start, end) {
            return PositionTarget::Lines { start, end };
        }
    }
    match point(position.old_line, position.new_line) {
        Some(point) => PositionTarget::Lines {
            start: point,
            end: point,
        },
        // A text position with no line at all can't be placed on lines.
        None => PositionTarget::File,
    }
}

fn range_point(end: &RangeEnd) -> Option<LinePoint> {
    point(end.old_line, end.new_line)
}

/// A line by the numbers it has. One with only an old number is a removed
/// line, on the base side; any other is on the head.
fn point(old_line: Option<u32>, new_line: Option<u32>) -> Option<LinePoint> {
    if old_line.is_none() && new_line.is_none() {
        return None;
    }
    let side = if new_line.is_none() {
        Side::Base
    } else {
        Side::Head
    };
    Some(LinePoint {
        side,
        old_line,
        new_line,
    })
}

// --- The conversation -------------------------------------------------------

/// What a system note records, for the notes that matter to a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SystemEvent {
    Approved,
    State(ChangeRequestState),
}

/// What a system note's text says happened. GitLab writes these in a fixed
/// wording; every note this doesn't know (a label added, a title changed, a
/// push) is not an event the conversation shows.
pub(super) fn system_event(body: &str) -> Option<SystemEvent> {
    let text = body.trim().to_ascii_lowercase();
    if text.starts_with("approved this merge request") {
        return Some(SystemEvent::Approved);
    }
    let state = if text.starts_with("closed") {
        ChangeRequestState::Closed
    } else if text.starts_with("reopened") {
        ChangeRequestState::Open
    } else if text.starts_with("merged") {
        ChangeRequestState::Merged
    } else if text.starts_with("marked") && marks_as(&text, "draft") {
        ChangeRequestState::Draft
    } else if text.starts_with("marked") && marks_as(&text, "ready") {
        ChangeRequestState::Open
    } else {
        return None;
    };
    Some(SystemEvent::State(state))
}

/// `marked this merge request as **draft**`, `marked as draft`.
fn marks_as(text: &str, word: &str) -> bool {
    text.contains(&format!("as **{word}**")) || text.contains(&format!("as {word}"))
}

/// The conversation's comments and events, in the order GitLab lists them
/// (the caller sorts them in with the pushes). The notes of a code thread are
/// the thread's, not the conversation's.
pub(super) fn timeline_of(discussions: &[Discussion], mr_url: &str) -> Vec<TimelineItem> {
    let mut items = Vec::new();
    for discussion in discussions.iter().filter(|d| !is_code_thread(d)) {
        for note in &discussion.notes {
            let at = millis(note.created_at.as_deref());
            if note.system {
                let body = note.body.as_deref().unwrap_or_default();
                match system_event(body) {
                    Some(SystemEvent::Approved) => items.push(TimelineItem::Review {
                        author: author(note.author.as_ref()),
                        verdict: ReviewerVerdict::Approved,
                        body_md: String::new(),
                        at,
                    }),
                    Some(SystemEvent::State(state)) => items.push(TimelineItem::State {
                        state,
                        by: Some(author(note.author.as_ref())),
                        at,
                    }),
                    None => {}
                }
            } else if note.position.is_none() {
                items.push(timeline_comment(note, mr_url));
            }
        }
    }
    items
}

pub(super) fn timeline_comment(note: &Note, mr_url: &str) -> TimelineItem {
    TimelineItem::Comment {
        id: note.id.to_string(),
        author: author(note.author.as_ref()),
        body_md: note.body.clone().unwrap_or_default(),
        at: millis(note.created_at.as_deref()),
        url: Some(note_url(mr_url, note.id)),
    }
}

#[cfg(test)]
#[path = "threads_tests.rs"]
mod tests;
