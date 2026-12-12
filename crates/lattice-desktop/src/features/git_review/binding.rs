//! Binding a conversation to a review (design §10.1).
//!
//! The page makes a review's chat in three calls, each owned by its feature:
//! it makes the conversation, binds it to the review's folder as an Explorer
//! thread (which also files it in the folder's space), and then binds it to
//! the review here. If this last call fails the conversation is an ordinary
//! Explorer thread of the repository, which is harmless; the page retries the
//! bind or deletes the conversation.

use super::binding_repository::{self, BindingFacts};
use super::errors::review_not_found;
use super::service::GitReviewService;
use lattice_core::domain::git_review::ReviewId;
use lattice_core::shared::{AppError, Result};
use std::path::Path;

impl GitReviewService {
    /// Makes `conversation_id` a chat about the review. Binding it again to
    /// the same review is no change, so a retry after a failure is safe.
    pub async fn bind_conversation(&self, conversation_id: &str, review: &ReviewId) -> Result<()> {
        binding_repository::bind_conversation(&self.database, conversation_id, review, |facts| {
            check_bindable(facts, review)
        })
        .await
    }
}

/// Whether the conversation may be bound to the review, as the facts stand.
///
/// A review of a folder is read beside a chat about that folder, so the chat
/// must already be bound to it as an Explorer thread, or the folder's tools
/// and its index would not be the review's. A review with no folder is read
/// beside a chat about none: one about another folder would give the review's
/// turn that folder's files. One chat reads one review: a chat that belongs
/// to another is not moved.
fn check_bindable(facts: &BindingFacts, review: &ReviewId) -> Result<()> {
    let Some(conversation) = &facts.conversation else {
        return Err(AppError::NotFound(
            "That conversation no longer exists.".to_owned(),
        ));
    };
    let Some(review_root) = &facts.review_root else {
        return Err(review_not_found());
    };
    if conversation
        .review_id
        .as_deref()
        .is_some_and(|bound| bound != review.as_str())
    {
        return Err(AppError::InvalidInput(
            "This chat already belongs to another review.".to_owned(),
        ));
    }
    match (review_root, conversation.explorer_root.as_deref()) {
        (Some(root), Some(bound)) if Path::new(bound) == Path::new(root) => Ok(()),
        (Some(_), _) => Err(AppError::InvalidInput(
            "This chat isn't about the review's folder, so it can't read the review.".to_owned(),
        )),
        (None, None) => Ok(()),
        (None, Some(_)) => Err(AppError::InvalidInput(
            "This chat is about a folder, and this review has none, so it can't read the review."
                .to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::git_review::binding_repository::ConversationFacts;

    fn review() -> ReviewId {
        ReviewId::parse("review-1").unwrap()
    }

    fn facts(
        conversation: Option<(Option<&str>, Option<&str>)>,
        review_root: Option<Option<&str>>,
    ) -> BindingFacts {
        BindingFacts {
            conversation: conversation.map(|(explorer_root, review_id)| ConversationFacts {
                explorer_root: explorer_root.map(str::to_owned),
                review_id: review_id.map(str::to_owned),
            }),
            review_root: review_root.map(|root| root.map(str::to_owned)),
        }
    }

    #[test]
    fn a_chat_about_the_reviews_folder_may_read_the_review() {
        assert!(check_bindable(
            &facts(
                Some((Some("/work/lattice"), None)),
                Some(Some("/work/lattice"))
            ),
            &review()
        )
        .is_ok());
        assert!(
            check_bindable(
                &facts(
                    Some((Some("/work/lattice/"), None)),
                    Some(Some("/work/lattice"))
                ),
                &review()
            )
            .is_ok(),
            "a trailing slash is the same folder"
        );
    }

    #[test]
    fn binding_again_to_the_same_review_is_no_change() {
        assert!(check_bindable(
            &facts(
                Some((Some("/work/lattice"), Some("review-1"))),
                Some(Some("/work/lattice"))
            ),
            &review()
        )
        .is_ok());
    }

    #[test]
    fn a_chat_of_another_folder_or_of_none_is_refused() {
        for explorer_root in [Some("/work/other"), None] {
            let refused = check_bindable(
                &facts(Some((explorer_root, None)), Some(Some("/work/lattice"))),
                &review(),
            )
            .unwrap_err();
            assert!(
                matches!(refused, AppError::InvalidInput(_)),
                "{explorer_root:?}: {refused}"
            );
        }
    }

    #[test]
    fn a_chat_that_reads_another_review_is_not_moved() {
        let refused = check_bindable(
            &facts(
                Some((Some("/work/lattice"), Some("review-2"))),
                Some(Some("/work/lattice")),
            ),
            &review(),
        )
        .unwrap_err();
        assert!(refused.to_string().contains("another review"), "{refused}");
    }

    #[test]
    fn a_review_with_no_folder_needs_no_folder_chat() {
        assert!(check_bindable(&facts(Some((None, None)), Some(None)), &review()).is_ok());
        let refused = check_bindable(
            &facts(Some((Some("/work/other"), None)), Some(None)),
            &review(),
        )
        .unwrap_err();
        assert!(
            matches!(refused, AppError::InvalidInput(_)),
            "a chat about another folder would lend the review its files: {refused}"
        );
    }

    #[test]
    fn a_conversation_or_a_review_that_is_gone_is_not_found() {
        assert!(matches!(
            check_bindable(&facts(None, Some(None)), &review()),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            check_bindable(&facts(Some((None, None)), None), &review()),
            Err(AppError::NotFound(_))
        ));
    }
}
