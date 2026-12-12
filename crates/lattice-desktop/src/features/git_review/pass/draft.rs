//! A comment the model proposed, checked and written as a draft (design §4.4,
//! §10.6).
//!
//! The checks are the ones `propose_comment` makes: the lines lie inside the
//! version of the file they name, no more than [`DRAFT_LINES_MOST`] of them,
//! and code the comment quotes in backticks appears in those lines or in the
//! three around them. They are the domain's (`capture`, `check_quotes`), run
//! here over the version text the pass already read for its prompt, so the
//! model is judged against the very lines it was shown.
//!
//! What passes is written through `GitReviewService::add_discussion` as the
//! assistant in the review's chat, so it is a draft the user accepts, it lands
//! on the latest round only, and the page is told (`git-review://changed`).

use super::reply::Finding;
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{AnchorDto, DiscussionDto, SideDto};
use lattice_core::domain::git_review::{
    capture, check_quotes, CommentBody, CommentKind, LineSpan, RepoPath, ReviewId, SnapshotId,
    Suggestion,
};
use lattice_core::shared::{AppError, Result};

/// The most lines one comment may be anchored to: the bound `propose_comment`
/// applies.
pub const DRAFT_LINES_MOST: u32 = 200;

/// A draft that passed its checks and is not written yet.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub place: AnchorDto,
    pub kind: CommentKind,
    pub body: CommentBody,
    pub suggestion: Option<Suggestion>,
    /// The lines the comment is about, and up to three above and below.
    pub above: Vec<String>,
    pub lines: Vec<String>,
    pub below: Vec<String>,
}

impl Prepared {
    /// The characters this draft takes when it is shown to the model to be
    /// checked: its lines with their context, its words, its replacement.
    pub fn size(&self) -> usize {
        let lines = [&self.above, &self.lines, &self.below]
            .into_iter()
            .flatten()
            .fold(0usize, |total, line| total.saturating_add(line.len()));
        let replacement = self
            .suggestion
            .as_ref()
            .map_or(0, |suggestion| suggestion.as_str().len());
        lines
            .saturating_add(self.body.as_str().len())
            .saturating_add(replacement)
    }
}

/// Checks `finding` against `version`, the text of the side of `path` it is
/// about in the round `snapshot`.
pub fn prepare(
    snapshot: &SnapshotId,
    path: &RepoPath,
    finding: &Finding,
    version: &str,
) -> Result<Prepared> {
    let lines = LineSpan::lines(finding.first, finding.last)?;
    if lines.count() > DRAFT_LINES_MOST {
        return Err(AppError::InvalidInput(format!(
            "A comment is about at most {DRAFT_LINES_MOST} lines; pick the lines it is about."
        )));
    }
    let anchor = capture(
        snapshot.clone(),
        finding.side,
        path.clone(),
        lines,
        None,
        version,
    )?;
    let anchored: Vec<&str> = anchor.text.iter().map(String::as_str).collect();
    let around: Vec<&str> = anchor
        .before
        .iter()
        .chain(&anchor.after)
        .map(String::as_str)
        .collect();
    check_quotes(&finding.body, &anchored, &around)?;
    let suggestion = finding
        .suggestion
        .as_deref()
        .filter(|suggestion| !suggestion.trim().is_empty())
        .map(Suggestion::parse)
        .transpose()?;
    Ok(Prepared {
        place: AnchorDto {
            snapshot_id: snapshot.as_str().to_owned(),
            side: SideDto::from(finding.side),
            path: path.as_str().to_owned(),
            start_line: lines.start(),
            line_count: lines.count(),
        },
        kind: finding.kind,
        body: CommentBody::parse(&finding.body)?,
        suggestion,
        above: anchor.before,
        lines: anchor.text,
        below: anchor.after,
    })
}

/// Whether the discussions already hold this very comment: on the same lines
/// of the same side, with the same words. A pass run again, or resumed after a
/// stop, does not draft what it has drafted.
pub fn is_duplicate(existing: &[DiscussionDto], draft: &Prepared) -> bool {
    existing.iter().any(|discussion| {
        discussion.anchor.path == draft.place.path
            && discussion.anchor.side == draft.place.side
            && discussion.anchor.start_line == draft.place.start_line
            && discussion.anchor.line_count == draft.place.line_count
            && discussion
                .comments
                .iter()
                .any(|comment| comment.body.trim() == draft.body.as_str())
    })
}

/// Whether two drafts of one answer are the same comment: the same lines of
/// the same side of the same file, in the same words. A model that lists a
/// finding twice is not written twice.
pub fn says_the_same(earlier: &Prepared, draft: &Prepared) -> bool {
    earlier.place.path == draft.place.path
        && earlier.place.side == draft.place.side
        && earlier.place.start_line == draft.place.start_line
        && earlier.place.line_count == draft.place.line_count
        && earlier.body.as_str() == draft.body.as_str()
}

impl GitReviewService {
    /// Writes a draft as the assistant of `conversation_id`.
    pub(super) async fn write_draft(
        &self,
        review: &ReviewId,
        conversation_id: &str,
        draft: &Prepared,
    ) -> Result<DiscussionDto> {
        self.add_discussion(
            review,
            draft.place.clone(),
            draft.kind,
            draft.body.clone(),
            draft.suggestion.clone(),
            Writer::Assistant {
                conversation_id: conversation_id.to_owned(),
                message_id: None,
            },
        )
        .await
    }
}

#[cfg(test)]
#[path = "draft_tests.rs"]
mod tests;
