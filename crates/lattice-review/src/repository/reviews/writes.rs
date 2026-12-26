//! Write units of work for reviews, rounds, files, stats, and "viewed" marks.

use super::reads::{file_in, latest_snapshot_in};
use super::{FileStats, ReviewRecord, SnapshotAppend, SnapshotRecord};
use crate::errors::{file_not_in_round, review_not_found};
use crate::kept::Keep;
use crate::repository::records::{comparison_to_json, lens_to_json};
use crate::repository::{bind_size, db_error, discussions, kept_blobs};
use crate::sources::BlobSpoolFile;
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, FileChange, GeneratedReason, RepoPath, ReviewId, ReviewState,
    SnapshotId,
};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use serde::Serialize;
use std::collections::HashMap;

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the review: {error}"))
}

/// Writes a review, its first round, that round's files and the versions of
/// them git does not keep, in one unit of work.
pub async fn create_review(
    db: &Database,
    review: &ReviewRecord,
    snapshot: &SnapshotRecord,
    files: &[FileChange],
    keep: &Keep<'_>,
) -> Result<()> {
    create_review_with_spool(db, review, snapshot, files, keep, None).await
}

/// Writes a review, its first round, that round's files, any spooled overflow
/// kept blobs, and the inline kept blobs in a single atomic SQLite write
/// transaction.
pub async fn create_review_with_spool(
    db: &Database,
    review: &ReviewRecord,
    snapshot: &SnapshotRecord,
    files: &[FileChange],
    keep: &Keep<'_>,
    spool: Option<BlobSpoolFile>,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    insert_review_in(&mut tx, review).await?;
    insert_snapshot_in(&mut tx, snapshot).await?;
    insert_files_in(&mut tx, &snapshot.id, files).await?;
    if let Some(spool) = spool {
        spool
            .flush_into_tx(&mut tx, &review.id, review.created_at)
            .await?;
    }
    kept_blobs::keep_in(
        &mut tx,
        &review.id,
        &snapshot.id,
        keep.blobs,
        keep.review_bytes,
        review.created_at,
    )
    .await?;
    tx.commit().await.map_err(save_error)
}

/// Appends a round: the snapshot and its files, the new anchor of every
/// discussion a refresh moved, the versions of files git does not keep that
/// the round read (and the ones the review no longer has room for, dropped),
/// and the review's own `updated_at` (and comparison, when it changed), in one
/// unit of work. Nothing is written when any part is refused, so a crash never
/// leaves a round whose discussions are still anchored to the one before, nor
/// a round without the versions it read.
pub async fn append_snapshot(db: &Database, append: &SnapshotAppend<'_>) -> Result<()> {
    append_snapshot_with_spool(db, append, None).await
}

/// Appends a round together with any spooled overflow kept blobs in a single
/// atomic SQLite write transaction. Conflict checks (`ensure_next_round_in`,
/// `discussions::ensure_unchanged_in`) run before any table or blob write, so
/// conflicts or crashes leave zero orphaned blobs.
pub async fn append_snapshot_with_spool(
    db: &Database,
    append: &SnapshotAppend<'_>,
    spool: Option<BlobSpoolFile>,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    ensure_next_round_in(&mut tx, append.review, append.snapshot.sequence).await?;
    discussions::ensure_unchanged_in(&mut tx, append.review, append.discussions_read).await?;
    insert_snapshot_in(&mut tx, append.snapshot).await?;
    insert_files_in(&mut tx, &append.snapshot.id, append.files).await?;
    for update in append.anchors {
        discussions::update_anchor_in(&mut tx, update).await?;
    }
    touch_review_in(
        &mut tx,
        append.review,
        append.comparison,
        append.root,
        append.title,
        append.now,
    )
    .await?;
    if let Some(spool) = spool {
        spool
            .flush_into_tx(&mut tx, append.review, append.now)
            .await?;
    }
    kept_blobs::keep_in(
        &mut tx,
        append.review,
        &append.snapshot.id,
        append.keep.blobs,
        append.keep.review_bytes,
        append.now,
    )
    .await?;
    tx.commit().await.map_err(save_error)
}

pub(in crate::repository) async fn insert_review_in(
    tx: &mut WriteTx,
    review: &ReviewRecord,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO git_reviews
            (id, root, title, comparison_json, lens_json, state, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(review.id.as_str())
    .bind(review.root.as_deref())
    .bind(&review.title)
    .bind(comparison_to_json(&review.comparison)?)
    .bind(lens_to_json(&review.lens)?)
    .bind(review.state.as_str())
    .bind(review.created_at)
    .bind(review.updated_at)
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

pub(in crate::repository) async fn insert_snapshot_in(
    tx: &mut WriteTx,
    snapshot: &SnapshotRecord,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO git_review_snapshots
            (id, review_id, sequence, base_commit, merge_base, head_kind, head_commit,
             fingerprint, truncated, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(snapshot.id.as_str())
    .bind(snapshot.review_id.as_str())
    .bind(i64::from(snapshot.sequence))
    .bind(snapshot.base_commit.as_ref().map(CommitId::as_str))
    .bind(snapshot.merge_base.as_ref().map(CommitId::as_str))
    .bind(snapshot.head_kind.as_str())
    .bind(snapshot.head_commit.as_ref().map(CommitId::as_str))
    .bind(&snapshot.fingerprint)
    .bind(i64::from(snapshot.truncated))
    .bind(snapshot.created_at)
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

pub(in crate::repository) async fn insert_files_in(
    tx: &mut WriteTx,
    snapshot: &SnapshotId,
    files: &[FileChange],
) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    // 17 bind parameters per row -> batch at SQLite's bind-parameter ceiling
    // instead of executing one statement per file while holding the write lock.
    let chunk_size = lattice_core::shared::persistence::bind_limit::rows_per_statement(17, 0);
    for (chunk_idx, chunk) in files.chunks(chunk_size).enumerate() {
        let base_position = chunk_idx * chunk_size;
        let mut builder: sqlx::QueryBuilder<sqlx::Sqlite> = sqlx::QueryBuilder::new(
            "INSERT INTO git_review_files \
             (snapshot_id, path, old_path, status, similarity, old_blob, new_blob, old_mode, \
              new_mode, old_size, new_size, added, removed, binary, generated, \
              whitespace_only, position) ",
        );
        builder.push_values(chunk.iter().enumerate(), |mut b, (offset, file)| {
            let (old, new) = (file.old.as_ref(), file.new.as_ref());
            let position = base_position + offset;
            b.push_bind(snapshot.as_str())
                .push_bind(file.path.as_str())
                .push_bind(file.old_path.as_ref().map(RepoPath::as_str))
                .push_bind(file.status.kind().as_str())
                .push_bind(file.status.similarity().map(i64::from))
                .push_bind(old.map(|blob| blob.id.as_str()))
                .push_bind(new.map(|blob| blob.id.as_str()))
                .push_bind(old.map(|blob| blob.mode.as_octal()))
                .push_bind(new.map(|blob| blob.mode.as_octal()))
                .push_bind(old.and_then(|blob| blob.size).map(bind_size))
                .push_bind(new.and_then(|blob| blob.size).map(bind_size))
                .push_bind(file.stats.map(|stats| i64::from(stats.added)))
                .push_bind(file.stats.map(|stats| i64::from(stats.removed)))
                .push_bind(i64::from(file.binary))
                .push_bind(file.generated.map(GeneratedReason::as_str))
                .push_bind(file.whitespace_only.map(i64::from))
                .push_bind(i64::try_from(position).unwrap_or(i64::MAX));
        });
        builder
            .build()
            .execute(&mut **tx)
            .await
            .map_err(save_error)?;
    }
    Ok(())
}

/// Refuses the append unless `sequence` is the round after the review's
/// latest.
pub(in crate::repository) async fn ensure_next_round_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    sequence: u32,
) -> Result<()> {
    let latest: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) FROM git_review_snapshots WHERE review_id = ?",
    )
    .bind(review.as_str())
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error("read the review's latest round"))?;
    if latest.saturating_add(1) != i64::from(sequence) {
        return Err(AppError::Conflict(
            "The review changed while it was being refreshed. Try again.".to_owned(),
        ));
    }
    Ok(())
}

/// Marks the review touched, and, when a new comparison is why, stores it,
/// optionally updates `root`, and stores the title that goes with it (`None`
/// keeps the title the review has).
pub(in crate::repository) async fn touch_review_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    comparison: Option<&ComparisonSpec>,
    root: Option<Option<&str>>,
    title: Option<&str>,
    now: i64,
) -> Result<()> {
    let result = match (comparison, root) {
        (Some(comparison), Some(new_root)) => {
            sqlx::query(
                "UPDATE git_reviews
                 SET comparison_json = ?, root = ?, title = COALESCE(?, title), updated_at = ?
                 WHERE id = ?",
            )
            .bind(comparison_to_json(comparison)?)
            .bind(new_root)
            .bind(title)
            .bind(now)
            .bind(review.as_str())
            .execute(&mut **tx)
            .await
        }
        (Some(comparison), None) => {
            sqlx::query(
                "UPDATE git_reviews
                 SET comparison_json = ?, title = COALESCE(?, title), updated_at = ?
                 WHERE id = ?",
            )
            .bind(comparison_to_json(comparison)?)
            .bind(title)
            .bind(now)
            .bind(review.as_str())
            .execute(&mut **tx)
            .await
        }
        (None, Some(new_root)) => {
            sqlx::query("UPDATE git_reviews SET root = ?, updated_at = ? WHERE id = ?")
                .bind(new_root)
                .bind(now)
                .bind(review.as_str())
                .execute(&mut **tx)
                .await
        }
        (None, None) => {
            sqlx::query("UPDATE git_reviews SET updated_at = ? WHERE id = ?")
                .bind(now)
                .bind(review.as_str())
                .execute(&mut **tx)
                .await
        }
    }
    .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(review_not_found());
    }
    Ok(())
}

#[derive(Serialize)]
struct StatsUpdateRow<'a> {
    path: &'a str,
    added: Option<i64>,
    removed: Option<i64>,
    whitespace_only: Option<i64>,
    binary: i64,
}

/// Writes what files' first diffs learned (stats, whitespace-only, binary)
/// into the round they came from, in one batched statement inside a single
/// unit of work.
pub async fn update_stats(db: &Database, snapshot: &SnapshotId, stats: &[FileStats]) -> Result<()> {
    if stats.is_empty() {
        return Ok(());
    }
    // Fold duplicate paths deterministically before the batched UPDATE ... FROM
    // so last-wins stats and monotonic `MAX(binary, ?)` match sequential writes.
    let mut merged: Vec<StatsUpdateRow<'_>> = Vec::with_capacity(stats.len());
    let mut index_by_path: HashMap<&str, usize> = HashMap::with_capacity(stats.len());
    for file in stats {
        let path = file.path.as_str();
        let added = file.stats.map(|stats| i64::from(stats.added));
        let removed = file.stats.map(|stats| i64::from(stats.removed));
        let whitespace_only = file.whitespace_only.map(i64::from);
        let binary = i64::from(file.binary);
        if let Some(&idx) = index_by_path.get(path) {
            if let Some(existing) = merged.get_mut(idx) {
                existing.added = added;
                existing.removed = removed;
                existing.whitespace_only = whitespace_only;
                existing.binary = existing.binary.max(binary);
            }
        } else {
            index_by_path.insert(path, merged.len());
            merged.push(StatsUpdateRow {
                path,
                added,
                removed,
                whitespace_only,
                binary,
            });
        }
    }
    let payload = serde_json::to_string(&merged).map_err(|error| {
        AppError::InternalError(format!("Could not encode file stats: {error}"))
    })?;
    let mut tx = db.begin_write().await.map_err(save_error)?;
    sqlx::query(
        "UPDATE git_review_files
         SET added = json_extract(u.value, '$.added'),
             removed = json_extract(u.value, '$.removed'),
             whitespace_only = json_extract(u.value, '$.whitespace_only'),
             binary = MAX(git_review_files.binary, json_extract(u.value, '$.binary'))
         FROM json_each(?2) AS u
         WHERE git_review_files.snapshot_id = ?1
           AND git_review_files.path = json_extract(u.value, '$.path')",
    )
    .bind(snapshot.as_str())
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}

/// Replaces what a round says the repository was like, for a refresh that
/// found the repository changed in ways the round does not show: the round
/// itself, its files and commits, stay as they are.
///
/// Only the review's latest round says where the repository stands. A round
/// another refresh has since followed with the next is left as it was: what
/// this refresh saw is not what that round was made from.
pub async fn update_fingerprint(
    db: &Database,
    snapshot: &SnapshotId,
    fingerprint: &str,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    sqlx::query(
        "UPDATE git_review_snapshots SET fingerprint = ?
         WHERE id = ?
           AND NOT EXISTS (SELECT 1 FROM git_review_snapshots later
                           WHERE later.review_id = git_review_snapshots.review_id
                             AND later.sequence > git_review_snapshots.sequence)",
    )
    .bind(fingerprint)
    .bind(snapshot.as_str())
    .execute(&mut *tx)
    .await
    .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}

/// Renames a review and marks it as touched.
pub async fn rename_review(db: &Database, id: &ReviewId, title: &str, now: i64) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let result = sqlx::query("UPDATE git_reviews SET title = ?, updated_at = ? WHERE id = ?")
        .bind(title)
        .bind(now)
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(review_not_found());
    }
    tx.commit().await.map_err(save_error)
}

pub async fn set_review_state(
    db: &Database,
    id: &ReviewId,
    state: ReviewState,
    now: i64,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let result = sqlx::query("UPDATE git_reviews SET state = ?, updated_at = ? WHERE id = ?")
        .bind(state.as_str())
        .bind(now)
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(review_not_found());
    }
    tx.commit().await.map_err(save_error)
}

/// Marks a file viewed at the version the review's latest round shows, or,
/// with `viewed: false`, clears the mark. The round is read in the same unit
/// of work that writes the mark, so the mark is about the version of the round
/// it was read from, and a review deleted meanwhile is not found rather than
/// a refused write.
pub async fn set_viewed(
    db: &Database,
    review: &ReviewId,
    path: &RepoPath,
    viewed: bool,
    now: i64,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let latest = latest_snapshot_in(&mut tx, review)
        .await?
        .ok_or_else(review_not_found)?;
    let file = file_in(&mut tx, &latest.id, path)
        .await?
        .ok_or_else(|| file_not_in_round(path))?;
    if viewed {
        let blob = file.viewed_blob().ok_or_else(|| {
            AppError::InvalidState(format!("{path} has no version to mark as viewed."))
        })?;
        sqlx::query(
            "INSERT INTO git_review_marks (review_id, path, viewed_blob, viewed_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(review_id, path) DO UPDATE SET
                viewed_blob = excluded.viewed_blob, viewed_at = excluded.viewed_at",
        )
        .bind(review.as_str())
        .bind(path.as_str())
        .bind(blob.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await
    } else {
        sqlx::query("DELETE FROM git_review_marks WHERE review_id = ? AND path = ?")
            .bind(review.as_str())
            .bind(path.as_str())
            .execute(&mut *tx)
            .await
    }
    .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}

/// Deletes a review. Its rounds, files, discussions, comments, marks and kept
/// blobs go with it, and conversations bound to it are left as ordinary
/// folder threads (`review_id` is set to NULL by the schema). A review that
/// is already gone is not an error.
pub async fn delete_review(db: &Database, id: &ReviewId) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    sqlx::query("DELETE FROM git_reviews WHERE id = ?")
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}
