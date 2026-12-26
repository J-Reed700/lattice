//! What Review keeps in `lattice.db`: reviews and their rounds (snapshots) with
//! the files each showed, discussions and their comments, "viewed" marks,
//! saved filters, per-repository settings, and the text of versions of files
//! that git does not keep.
//!
//! The only code in the feature that runs SQL. Every operation that changes
//! more than one row is one unit of work (`begin_write()`), and the helpers
//! that write inside it take `&mut WriteTx`, so a crash or a refused row
//! leaves nothing half-written. Rows are private to this module: callers get
//! domain values (`FileChange`, `Anchor`, `Filter`, …) and small records of
//! them, never a `sqlx` row. The JSON columns are written through private
//! serde records (`records`), because the domain has no serde.

pub mod discussions;
mod forge_hosts;
mod forge_links;
mod forge_publish;
mod forge_records;
mod forge_sync;
mod kept_blobs;
mod lenses;
mod passes;
mod presets;
mod records;
mod reviews;
mod rounds;
mod settings;

pub use discussions::{
    comment_gone, discussion_gone, discussions_holding, edit, find_discussion, insert_discussion,
    list_discussions, mark_sent, review_discussions, AnchorUpdate, DiscussionCount, FileScope,
    Select, StoredDiscussion,
};
#[cfg(test)]
pub use discussions::{insert_test_discussion, TestDiscussion};
pub use forge_hosts::{
    find_host, list_hosts, record_verified, remove_host, save_host, HostRecord, HostRemoval,
};
pub use forge_links::{
    append_linked_snapshot, attach_root, comment_authors, create_linked_review, latest_source,
    link, review_of, save_state, touch_synced, LinkRecord, LinkState, SnapshotSource,
};
pub use forge_publish::{finish_submission, save_pending_review};
pub use forge_records::{PendingReview, StoredValidators};
pub use forge_sync::{apply_sync, ThreadUpdate, ThreadWrites};
pub use kept_blobs::{kept_texts, upsert_blobs_in as upsert_kept_blobs_in};
pub use lenses::{delete_lens, list_lenses, save_lens, update_review_lens, SavedReviewLensRecord};
pub use passes::queue_pass;
pub use presets::{delete_preset, list_presets, reorder_presets, save_preset, Preset};
pub use reviews::{
    append_snapshot, append_snapshot_with_spool, create_review, create_review_with_spool,
    delete_review, latest_folder_baseline_files, list_reviews, rename_review, review_conversations,
    review_record, review_summary, review_with_latest, set_review_state, set_viewed,
    snapshot_context, snapshot_file, snapshot_file_on, snapshot_files, snapshot_files_by_sequence,
    snapshot_listing, update_fingerprint, update_stats, FileStats, ReviewRecord, ReviewSummary,
    SnapshotAppend, SnapshotListing, SnapshotRecord,
};
pub use rounds::round_head;
pub use settings::{read_settings, save_settings, RepositorySettings};

use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;
use sqlx::Row;

/// A database failure, worded as "Failed to <action>: <driver's message>".
fn db_error<E: std::fmt::Display>(action: &'static str) -> impl Fn(E) -> AppError {
    move |error| AppError::Database(format!("Failed to {action}: {error}"))
}

fn text(row: &SqliteRow, column: &str) -> Result<String> {
    row.try_get::<String, _>(column)
        .map_err(db_error("read a stored review value"))
}

fn optional_text(row: &SqliteRow, column: &str) -> Result<Option<String>> {
    row.try_get::<Option<String>, _>(column)
        .map_err(db_error("read a stored review value"))
}

fn integer(row: &SqliteRow, column: &str) -> Result<i64> {
    row.try_get::<i64, _>(column)
        .map_err(db_error("read a stored review value"))
}

fn optional_integer(row: &SqliteRow, column: &str) -> Result<Option<i64>> {
    row.try_get::<Option<i64>, _>(column)
        .map_err(db_error("read a stored review value"))
}

/// A stored count or number, which is never negative or past `u32`.
fn count(row: &SqliteRow, column: &str) -> Result<u32> {
    narrow(integer(row, column)?)
}

fn optional_count(row: &SqliteRow, column: &str) -> Result<Option<u32>> {
    optional_integer(row, column)?.map(narrow).transpose()
}

fn narrow(value: i64) -> Result<u32> {
    u32::try_from(value).map_err(|_| {
        AppError::InvalidData(format!("A stored review number is out of range: {value}"))
    })
}

fn flag(row: &SqliteRow, column: &str) -> Result<bool> {
    Ok(integer(row, column)? != 0)
}

/// A byte size bound to a column.
fn bind_size(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
