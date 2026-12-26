//! Reviews, their rounds (snapshots), the files each round showed, and the
//! user's "viewed" marks (design §8.1, §8.2).

mod reads;
mod rows;
mod writes;

pub use reads::{
    latest_folder_baseline_files, list_reviews, review_conversations, review_record,
    review_summary, review_with_latest, snapshot_context, snapshot_file, snapshot_file_on,
    snapshot_files, snapshot_files_by_sequence, snapshot_listing,
};
pub use writes::{
    append_snapshot, append_snapshot_with_spool, create_review, create_review_with_spool,
    delete_review, rename_review, set_review_state, set_viewed, update_fingerprint, update_stats,
};
pub(super) use writes::{
    ensure_next_round_in, insert_files_in, insert_review_in, insert_snapshot_in, touch_review_in,
};

use super::discussions::{AnchorUpdate, DiscussionCount};
use crate::kept::Keep;
use lattice_core::domain::git_review::viewed::Mark;
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, DiscussionId, FileChange, HeadKind, LineStats, RepoPath, ReviewId,
    ReviewLens, ReviewState, SnapshotId,
};
use std::collections::HashMap;

/// A review: one repository's comparison or non-Git document/folder review, as
/// the user asked it.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRecord {
    pub id: ReviewId,
    /// The canonical worktree or folder root; `None` for a change request
    /// reviewed without a clone or a standalone document review.
    pub root: Option<String>,
    pub title: String,
    pub comparison: ComparisonSpec,
    pub lens: ReviewLens,
    pub state: ReviewState,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One round: the comparison resolved at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRecord {
    pub id: SnapshotId,
    pub review_id: ReviewId,
    /// From 1.
    pub sequence: u32,
    /// `None` for the empty tree, and for an index base.
    pub base_commit: Option<CommitId>,
    pub merge_base: Option<CommitId>,
    pub head_kind: HeadKind,
    pub head_commit: Option<CommitId>,
    /// What the round resolved to, encoded by the feature (`fingerprint.rs`).
    pub fingerprint: String,
    /// The change set hit a bound.
    pub truncated: bool,
    pub created_at: i64,
}

/// A review in a list, with its latest round and what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewSummary {
    pub review: ReviewRecord,
    pub snapshot: SnapshotRecord,
    pub files_changed: u32,
    /// Over the files that are not generated, as the pending count is: a
    /// generated file's own counts, once known, belong to its column.
    pub added: u32,
    pub removed: u32,
    /// Files whose stats are still to be computed (binary files, submodules
    /// and generated files have none to compute: a generated file is not read
    /// for them, and its counts are not shown).
    pub stats_pending: u32,
    pub open_discussions: u32,
    pub draft_comments: u32,
    pub unsent_comments: u32,
}

/// What a file's first diff learned, written back to the round it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStats {
    pub path: RepoPath,
    /// `None` for a file found to be binary.
    pub stats: Option<LineStats>,
    pub whitespace_only: Option<bool>,
    pub binary: bool,
}

/// A round to append: its files and where every discussion's anchor landed.
pub struct SnapshotAppend<'a> {
    pub review: &'a ReviewId,
    /// Its `sequence` must be the one after the review's latest, or the
    /// append is refused: another refresh got there first.
    pub snapshot: &'a SnapshotRecord,
    pub files: &'a [FileChange],
    /// The review's new comparison, when the round comes from changing it.
    pub comparison: Option<&'a ComparisonSpec>,
    /// The review's new canonical root, when a comparison change moves or clears
    /// the folder root (`None` keeps the existing `git_reviews.root`).
    pub root: Option<Option<&'a str>>,
    /// The review's new title, with a new comparison: for a review still named
    /// after its old one.
    pub title: Option<&'a str>,
    /// The anchors the refresh moved, one per re-anchored discussion.
    pub anchors: &'a [AnchorUpdate],
    /// Every discussion the refresh read. The append is refused when the
    /// review holds others by now, which no one has re-anchored.
    pub discussions_read: &'a [DiscussionId],
    /// The versions of files git does not keep that the round read, written
    /// with it (design §8.2).
    pub keep: &'a Keep<'a>,
    pub now: i64,
}

/// A round, the review it belongs to, and how far the review has got.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotContext {
    pub review: ReviewRecord,
    pub snapshot: SnapshotRecord,
    /// The review's latest round, which may be a later one than `snapshot`.
    pub latest_sequence: u32,
}

/// A round with everything a file list needs, read together.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotListing {
    pub context: SnapshotContext,
    /// In tree order.
    pub files: Vec<FileChange>,
    pub marks: Vec<Mark>,
    /// Discussions per path, over the whole review.
    pub discussions: HashMap<String, DiscussionCount>,
}
