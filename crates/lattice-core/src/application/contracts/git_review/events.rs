//! What the page is told while a review is open (design §6.7).
//!
//! One event, `git-review://changed`. It says what kind of thing moved, never
//! the new data: the page asks for that with the queries it already has, so a
//! burst of events cannot disagree with what a query returns.

use crate::domain::git_review::ReviewId;
use serde::{Deserialize, Serialize};

/// The event's name. A single event for every window: each one filters by
/// `review_id`.
pub const REVIEW_CHANGED_EVENT: &str = "git-review://changed";

/// A review's repository or discussions moved. `head_moved` and `files_changed`
/// say how the repository stands against the review's latest round now, not
/// what just changed: an event with both false says it matches the round again
/// (an edit was undone), so the page can drop its banner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewChangedDto {
    pub review_id: String,
    /// The head commit is another one: a new commit, a rebase, a checkout.
    pub head_moved: bool,
    /// The base, the staged files or the files on disk differ from the
    /// latest round.
    pub files_changed: bool,
    /// Some ref moved, so the pickers' lists of branches and tags are out of
    /// date.
    pub refs_changed: bool,
    /// A discussion or comment was written outside the page's own mutations:
    /// the model drafted one during a chat turn.
    pub discussions_changed: bool,
    /// A sync found something new on the code host of a linked change
    /// request: the page asks again for the change request, its conversation
    /// and the discussions.
    pub forge_changed: bool,
}

impl ReviewChangedDto {
    /// Only the discussions changed.
    pub fn discussions(review: &ReviewId) -> Self {
        Self {
            review_id: review.as_str().to_owned(),
            head_moved: false,
            files_changed: false,
            refs_changed: false,
            discussions_changed: true,
            forge_changed: false,
        }
    }

    /// A sync found something new on the code host. Its threads are
    /// discussions, so the discussions changed too; `head_moved` says the
    /// request has commits the latest round does not.
    pub fn forge(review: &ReviewId, head_moved: bool) -> Self {
        Self {
            review_id: review.as_str().to_owned(),
            head_moved,
            files_changed: false,
            refs_changed: false,
            discussions_changed: true,
            forge_changed: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_names_follow_the_design() {
        let event = ReviewChangedDto::discussions(&ReviewId::parse("r1").unwrap());
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["reviewId"], "r1");
        assert_eq!(json["discussionsChanged"], true);
        for quiet in ["headMoved", "filesChanged", "refsChanged", "forgeChanged"] {
            assert_eq!(json[quiet], false, "{quiet}");
        }
        assert_eq!(REVIEW_CHANGED_EVENT, "git-review://changed");
    }

    #[test]
    fn a_sync_that_found_something_says_the_host_changed_and_whether_commits_came() {
        let event = ReviewChangedDto::forge(&ReviewId::parse("r1").unwrap(), true);
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["forgeChanged"], true);
        assert_eq!(json["headMoved"], true);
        assert_eq!(json["discussionsChanged"], true);
        assert_eq!(json["filesChanged"], false);
    }
}
