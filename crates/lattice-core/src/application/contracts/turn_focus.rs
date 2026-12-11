//! What a bound chat turn is told about the surface beside it: one optional
//! member per bound surface (docs/design/2026-12-11-review.md §10.3).

use super::explorer::ExplorerFocusDto;
use super::git_review::GitReviewFocusDto;

/// What each surface beside the chat is showing as a turn is sent.
///
/// Every member is whatever the request carried, unchecked. The turn source
/// that owns a surface's binding drops a focus that no longer resolves
/// (Explorer drops an open file its folder does not hold, Review a round
/// other than the latest), and a conversation bound to no surface ignores
/// them all.
///
/// Not a wire type: it is built from the request's `ToolPreferences` in one
/// place and passed to `ChatStorage::turn_source`, so a surface added later
/// is one more member here and no change to that signature.
#[derive(Debug, Clone, Default)]
pub struct TurnFocus {
    /// The file open in Explorer and its selected lines.
    pub explorer: Option<ExplorerFocusDto>,
    /// The column a review is focused on, its selected lines and the columns
    /// on screen.
    pub git_review: Option<GitReviewFocusDto>,
}
