//! Publishing a review's comments to its code host, on the wire
//! (docs/design/2026-12-11-review.md §11.7, §11.10).
//!
//! Kept apart from the reading contracts (`forge`): publishing is its own
//! step of the forge work and ships on its own. Nothing here is a way for
//! the model to publish: every one of these is what the page sends when a
//! person acts.

use crate::domain::git_review::forge::ReviewVerdict;
use crate::domain::git_review::PublishState;
use serde::{Deserialize, Serialize};

/// How far a comment has got toward the code host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PublishStateDto {
    /// In Lattice only.
    Local,
    /// In the review being built: it goes with "Submit review".
    Pending,
    Published,
    /// The host refused it; the reason is on the comment.
    Failed,
}

impl From<PublishState> for PublishStateDto {
    fn from(state: PublishState) -> Self {
        match state {
            PublishState::Local => Self::Local,
            PublishState::Pending => Self::Pending,
            PublishState::Published => Self::Published,
            PublishState::Failed => Self::Failed,
        }
    }
}

/// Where a comment the person wrote goes next: kept here, or into the review
/// being built. Publishing is its own act (`git_review_comment_now`, or
/// submitting the review).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PublishModeDto {
    Local,
    Pending,
}

impl From<PublishModeDto> for PublishState {
    fn from(mode: PublishModeDto) -> Self {
        match mode {
            PublishModeDto::Local => Self::Local,
            PublishModeDto::Pending => Self::Pending,
        }
    }
}

/// The verdict a submitted review carries. Which of them a host takes is in
/// its capabilities; the menu offers only those.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewVerdictDto {
    Comment,
    Approve,
    RequestChanges,
}

impl From<ReviewVerdictDto> for ReviewVerdict {
    fn from(verdict: ReviewVerdictDto) -> Self {
        match verdict {
            ReviewVerdictDto::Comment => Self::Comment,
            ReviewVerdictDto::Approve => Self::Approve,
            ReviewVerdictDto::RequestChanges => Self::RequestChanges,
        }
    }
}

/// A comment the host did not take, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FailedCommentDto {
    pub comment_id: String,
    pub error: String,
}

/// What submitting a review did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubmitOutcomeDto {
    /// Comments of the review now on the host, from this try or an earlier
    /// one.
    pub published: u32,
    /// What didn't go. While any comment has failed the review itself is not
    /// sent; submitting again continues from the first one without an id.
    pub failed: Vec<FailedCommentDto>,
    /// Why the review's summary didn't go, when it didn't. The summary is not
    /// a comment, so it is never in `failed`; like a failed comment it keeps
    /// the review from being sent, and submitting again tries it again.
    pub summary_error: Option<String>,
    /// Replies that were to resolve their threads and did not. The replies
    /// are on the host; these are not failures to retry.
    pub resolve_errors: Vec<FailedCommentDto>,
    /// The review reached the host with its verdict.
    pub verdict_applied: bool,
    /// Why the verdict didn't apply, when the rest of the review did.
    pub verdict_error: Option<String>,
    /// The review on the host.
    pub web_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spellings_the_page_sends_and_reads_are_fixed() {
        for state in PublishState::ALL {
            assert_eq!(
                serde_json::to_value(PublishStateDto::from(*state)).unwrap(),
                state.as_str()
            );
        }
        for (verdict, spelling) in [
            (ReviewVerdictDto::Comment, "comment"),
            (ReviewVerdictDto::Approve, "approve"),
            (ReviewVerdictDto::RequestChanges, "requestChanges"),
        ] {
            assert_eq!(serde_json::to_value(verdict).unwrap(), spelling);
        }
        assert_eq!(
            ReviewVerdict::from(ReviewVerdictDto::RequestChanges),
            ReviewVerdict::RequestChanges
        );
    }

    #[test]
    fn a_comment_can_be_kept_local_or_made_pending_and_nothing_else() {
        assert_eq!(
            PublishState::from(PublishModeDto::Local),
            PublishState::Local
        );
        assert_eq!(
            PublishState::from(PublishModeDto::Pending),
            PublishState::Pending
        );
        let published: Result<PublishModeDto, _> =
            serde_json::from_value(serde_json::json!("published"));
        assert!(
            published.is_err(),
            "the page can't put a comment on the host by naming a state"
        );
    }

    #[test]
    fn an_outcome_names_what_failed_and_why() {
        let outcome = SubmitOutcomeDto {
            published: 2,
            failed: vec![FailedCommentDto {
                comment_id: "c3".to_owned(),
                error: "The line isn't in the diff".to_owned(),
            }],
            summary_error: Some("The host is busy".to_owned()),
            resolve_errors: Vec::new(),
            verdict_applied: false,
            verdict_error: None,
            web_url: None,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["failed"][0]["commentId"], "c3");
        assert_eq!(json["summaryError"], "The host is busy");
        assert_eq!(json["verdictApplied"], false);
        assert!(json["webUrl"].is_null());
    }
}
