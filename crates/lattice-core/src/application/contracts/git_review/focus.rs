//! What the review page tells a chat turn it is showing (design §10.3).
//!
//! It rides along on each turn of a conversation bound to a review, inside
//! the request's tool preferences. It is whatever the page held when the
//! message was sent, unchecked: the review's turn drops a focus that names a
//! round other than the latest, or a file that is not in it.

use super::diff::LineSpanDto;
use super::discussion::SideDto;
use super::filter::FilterDto;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitReviewFocusDto {
    pub review_id: String,
    /// The round the page is showing.
    pub snapshot_id: String,
    /// The focused column's file.
    pub path: Option<String>,
    pub side: Option<SideDto>,
    /// The lines selected in the focused column, on `side`.
    pub selection: Option<LineSpanDto>,
    /// The columns on screen, in order.
    pub visible_paths: Vec<String>,
    /// The page's filter, when it sends one: the turn's list of changed files
    /// then shows what the filter shows and says what it hides. Without it
    /// the block lists the whole round.
    #[serde(default)]
    pub filter: Option<FilterDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focus_without_a_filter_reads_as_one_with_none() {
        let focus: GitReviewFocusDto = serde_json::from_value(serde_json::json!({
            "reviewId": "r1",
            "snapshotId": "s1",
            "path": "src/a.rs",
            "side": "head",
            "selection": { "start": 11, "count": 2 },
            "visiblePaths": ["src/a.rs", "src/b.rs"],
        }))
        .unwrap();
        assert_eq!(focus.side, Some(SideDto::Head));
        assert_eq!(
            focus.selection,
            Some(LineSpanDto {
                start: 11,
                count: 2
            })
        );
        assert_eq!(focus.visible_paths, ["src/a.rs", "src/b.rs"]);
        assert!(focus.filter.is_none());
    }

    #[test]
    fn a_focus_with_nothing_focused_is_the_page_alone() {
        let focus: GitReviewFocusDto = serde_json::from_value(serde_json::json!({
            "reviewId": "r1",
            "snapshotId": "s1",
            "path": null,
            "side": null,
            "selection": null,
            "visiblePaths": [],
        }))
        .unwrap();
        assert!(focus.path.is_none() && focus.selection.is_none());
        assert!(focus.visible_paths.is_empty());
    }
}
