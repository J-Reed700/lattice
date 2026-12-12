//! Reviews, their rounds (snapshots), the files each round showed, and the
//! user's "viewed" marks (design §8.1, §8.2).

use super::discussions::{self, AnchorUpdate, DiscussionCount};
use super::kept_blobs;
use super::records::{comparison_from_json, comparison_to_json};
use super::{
    bind_size, count, db_error, flag, integer, optional_count, optional_integer, optional_text,
    text,
};
use crate::features::git_review::errors::{file_not_in_round, review_not_found, unreadable};
use crate::features::git_review::kept::Keep;
use lattice_core::domain::git_review::viewed::Mark;
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeKind, ChangeStatus, CommitId, ComparisonSpec, DiscussionId, FileChange,
    FileMode, GeneratedReason, HeadKind, LineStats, RepoPath, ReviewId, ReviewState, Side,
    SnapshotId,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;
use sqlx::SqliteConnection;
use std::collections::HashMap;

/// A review: one repository's comparison, as the user asked it.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRecord {
    pub id: ReviewId,
    /// The canonical worktree root; `None` for a change request reviewed
    /// without a clone.
    pub root: Option<String>,
    pub title: String,
    pub comparison: ComparisonSpec,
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

/// The review's columns under the names `review_from_row` reads, so a review
/// can be read beside a round's own `id` and `review_id`.
macro_rules! review_select {
    () => {
        "SELECT id AS r_id, root AS r_root, title AS r_title, comparison_json AS r_comparison, \
         state AS r_state, created_at AS r_created_at, updated_at AS r_updated_at \
         FROM git_reviews"
    };
}

macro_rules! snapshot_select {
    () => {
        "SELECT id, review_id, sequence, base_commit, merge_base, head_kind, head_commit, \
         fingerprint, truncated, created_at FROM git_review_snapshots"
    };
}

macro_rules! file_select {
    () => {
        "SELECT path, old_path, status, similarity, old_blob, new_blob, old_mode, new_mode, \
         old_size, new_size, added, removed, binary, generated, whitespace_only \
         FROM git_review_files"
    };
}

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
    let mut tx = db.begin_write().await.map_err(save_error)?;
    insert_review_in(&mut tx, review).await?;
    insert_snapshot_in(&mut tx, snapshot).await?;
    insert_files_in(&mut tx, &snapshot.id, files).await?;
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
        append.title,
        append.now,
    )
    .await?;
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

pub(super) async fn insert_review_in(tx: &mut WriteTx, review: &ReviewRecord) -> Result<()> {
    sqlx::query(
        "INSERT INTO git_reviews (id, root, title, comparison_json, state, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(review.id.as_str())
    .bind(review.root.as_deref())
    .bind(&review.title)
    .bind(comparison_to_json(&review.comparison)?)
    .bind(review.state.as_str())
    .bind(review.created_at)
    .bind(review.updated_at)
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

pub(super) async fn insert_snapshot_in(tx: &mut WriteTx, snapshot: &SnapshotRecord) -> Result<()> {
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

pub(super) async fn insert_files_in(
    tx: &mut WriteTx,
    snapshot: &SnapshotId,
    files: &[FileChange],
) -> Result<()> {
    for (position, file) in files.iter().enumerate() {
        let (old, new) = (file.old.as_ref(), file.new.as_ref());
        sqlx::query(
            "INSERT INTO git_review_files
                (snapshot_id, path, old_path, status, similarity, old_blob, new_blob, old_mode,
                 new_mode, old_size, new_size, added, removed, binary, generated,
                 whitespace_only, position)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(snapshot.as_str())
        .bind(file.path.as_str())
        .bind(file.old_path.as_ref().map(RepoPath::as_str))
        .bind(file.status.kind().as_str())
        .bind(file.status.similarity().map(i64::from))
        .bind(old.map(|blob| blob.id.as_str()))
        .bind(new.map(|blob| blob.id.as_str()))
        .bind(old.map(|blob| blob.mode.as_octal()))
        .bind(new.map(|blob| blob.mode.as_octal()))
        .bind(old.and_then(|blob| blob.size).map(bind_size))
        .bind(new.and_then(|blob| blob.size).map(bind_size))
        .bind(file.stats.map(|stats| i64::from(stats.added)))
        .bind(file.stats.map(|stats| i64::from(stats.removed)))
        .bind(i64::from(file.binary))
        .bind(file.generated.map(GeneratedReason::as_str))
        .bind(file.whitespace_only.map(i64::from))
        .bind(i64::try_from(position).unwrap_or(i64::MAX))
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    }
    Ok(())
}

/// Refuses the append unless `sequence` is the round after the review's
/// latest.
pub(super) async fn ensure_next_round_in(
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

/// Marks the review touched, and, when a new comparison is why, stores it and
/// the title that goes with it (`None` keeps the title the review has).
pub(super) async fn touch_review_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    comparison: Option<&ComparisonSpec>,
    title: Option<&str>,
    now: i64,
) -> Result<()> {
    let result = match comparison {
        Some(comparison) => {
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
        None => {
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

/// Writes what files' first diffs learned (stats, whitespace-only, binary)
/// into the round they came from, in one unit of work.
pub async fn update_stats(db: &Database, snapshot: &SnapshotId, stats: &[FileStats]) -> Result<()> {
    if stats.is_empty() {
        return Ok(());
    }
    let mut tx = db.begin_write().await.map_err(save_error)?;
    for file in stats {
        sqlx::query(
            "UPDATE git_review_files
             SET added = ?, removed = ?, whitespace_only = ?, binary = MAX(binary, ?)
             WHERE snapshot_id = ? AND path = ?",
        )
        .bind(file.stats.map(|stats| i64::from(stats.added)))
        .bind(file.stats.map(|stats| i64::from(stats.removed)))
        .bind(file.whitespace_only.map(i64::from))
        .bind(i64::from(file.binary))
        .bind(snapshot.as_str())
        .bind(file.path.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    }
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

/// The ids of the review's top-level conversations; their tangents go with
/// them when they are deleted.
pub async fn review_conversations(db: &Database, id: &ReviewId) -> Result<Vec<String>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the review's conversations"))?;
    let ids = sqlx::query_scalar(
        "SELECT id FROM conversations WHERE review_id = ? AND tangent_parent_id IS NULL",
    )
    .bind(id.as_str())
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("list the review's conversations"))?;
    read.commit()
        .await
        .map_err(db_error("list the review's conversations"))?;
    Ok(ids)
}

pub async fn review_record(db: &Database, id: &ReviewId) -> Result<Option<ReviewRecord>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let review = review_in(&mut read, id).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(review)
}

/// The review and its latest round, read together.
pub async fn review_with_latest(
    db: &Database,
    id: &ReviewId,
) -> Result<Option<(ReviewRecord, SnapshotRecord)>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let Some(review) = review_in(&mut read, id).await? else {
        return Ok(None);
    };
    let latest = latest_snapshot_in(&mut read, id).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(latest.map(|snapshot| (review, snapshot)))
}

async fn review_in(conn: &mut SqliteConnection, id: &ReviewId) -> Result<Option<ReviewRecord>> {
    sqlx::query(concat!(review_select!(), " WHERE id = ?"))
        .bind(id.as_str())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_error("read the review"))?
        .as_ref()
        .map(review_from_row)
        .transpose()
}

async fn latest_snapshot_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
) -> Result<Option<SnapshotRecord>> {
    sqlx::query(concat!(
        snapshot_select!(),
        " WHERE review_id = ? ORDER BY sequence DESC LIMIT 1"
    ))
    .bind(review.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's latest round"))?
    .as_ref()
    .map(snapshot_from_row)
    .transpose()
}

/// Reviews, most recently touched first, each with its latest round; those of
/// one repository when `root` is given.
pub async fn list_reviews(db: &Database, root: Option<&str>) -> Result<Vec<ReviewSummary>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the reviews"))?;
    let summaries = summaries_in(&mut read, root, None).await?;
    read.commit().await.map_err(db_error("list the reviews"))?;
    Ok(summaries)
}

pub async fn review_summary(db: &Database, id: &ReviewId) -> Result<Option<ReviewSummary>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let summaries = summaries_in(&mut read, None, Some(id)).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(summaries.into_iter().next())
}

/// Every review has a first round the moment it exists, so the join drops
/// none.
async fn summaries_in(
    conn: &mut SqliteConnection,
    root: Option<&str>,
    id: Option<&ReviewId>,
) -> Result<Vec<ReviewSummary>> {
    sqlx::query(
        "SELECT r.id AS r_id, r.root AS r_root, r.title AS r_title,
                r.comparison_json AS r_comparison, r.state AS r_state,
                r.created_at AS r_created_at, r.updated_at AS r_updated_at,
                s.id, s.review_id, s.sequence, s.base_commit, s.merge_base, s.head_kind,
                s.head_commit, s.fingerprint, s.truncated, s.created_at,
                (SELECT COUNT(*) FROM git_review_files f WHERE f.snapshot_id = s.id)
                    AS files_changed,
                (SELECT COALESCE(SUM(f.added), 0) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.generated IS NULL) AS added,
                (SELECT COALESCE(SUM(f.removed), 0) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.generated IS NULL) AS removed,
                (SELECT COUNT(*) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.added IS NULL AND f.binary = 0
                      AND f.generated IS NULL AND f.status != 'submodule') AS stats_pending,
                (SELECT COUNT(*) FROM git_review_discussions d
                    WHERE d.review_id = r.id AND d.state = 'open') AS open_discussions,
                (SELECT COUNT(*) FROM git_review_comments c
                    JOIN git_review_discussions d ON d.id = c.discussion_id
                    WHERE d.review_id = r.id AND c.status = 'draft') AS draft_comments,
                (SELECT COUNT(*) FROM git_review_comments c
                    JOIN git_review_discussions d ON d.id = c.discussion_id
                    WHERE d.review_id = r.id AND c.status = 'posted' AND c.author != 'forge'
                      AND c.sent_at IS NULL) AS unsent_comments
         FROM git_reviews r
         JOIN git_review_snapshots s ON s.review_id = r.id
           AND s.sequence = (SELECT MAX(sequence) FROM git_review_snapshots
                             WHERE review_id = r.id)
         WHERE (?1 IS NULL OR r.root = ?1) AND (?2 IS NULL OR r.id = ?2)
         ORDER BY r.updated_at DESC, r.id",
    )
    .bind(root)
    .bind(id.map(ReviewId::as_str))
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("list the reviews"))?
    .iter()
    .map(|row| -> Result<ReviewSummary> {
        Ok(ReviewSummary {
            review: review_from_row(row)?,
            snapshot: snapshot_from_row(row)?,
            files_changed: count(row, "files_changed")?,
            added: count(row, "added")?,
            removed: count(row, "removed")?,
            stats_pending: count(row, "stats_pending")?,
            open_discussions: count(row, "open_discussions")?,
            draft_comments: count(row, "draft_comments")?,
            unsent_comments: count(row, "unsent_comments")?,
        })
    })
    .collect()
}

/// A round of the review with its files, the review's marks and its
/// discussion counts, in one read; `None` when the review has no such round.
pub async fn snapshot_listing(
    db: &Database,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotListing>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's files"))?;
    let Some(context) = context_in(&mut read, review, snapshot).await? else {
        return Ok(None);
    };
    let files = files_in(&mut read, snapshot).await?;
    let marks = marks_in(&mut read, review).await?;
    let discussions = discussions::counts_in(&mut read, review).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's files"))?;
    Ok(Some(SnapshotListing {
        context,
        files,
        marks,
        discussions,
    }))
}

/// A round with its review and the review's latest round number; `None` when
/// the review has no such round.
pub async fn snapshot_context(
    db: &Database,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotContext>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's round"))?;
    let context = context_in(&mut read, review, snapshot).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's round"))?;
    Ok(context)
}

async fn context_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotContext>> {
    let Some(record) = review_in(conn, review).await? else {
        return Ok(None);
    };
    let Some(round) = snapshot_in(conn, review, snapshot).await? else {
        return Ok(None);
    };
    let latest_sequence = latest_snapshot_in(conn, review)
        .await?
        .map_or(round.sequence, |latest| latest.sequence);
    Ok(Some(SnapshotContext {
        review: record,
        snapshot: round,
        latest_sequence,
    }))
}

/// Every file of a round, in tree order.
pub async fn snapshot_files(db: &Database, snapshot: &SnapshotId) -> Result<Vec<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's files"))?;
    let files = files_in(&mut read, snapshot).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's files"))?;
    Ok(files)
}

/// One file of a round; `None` when the round does not list it.
pub async fn snapshot_file(
    db: &Database,
    snapshot: &SnapshotId,
    path: &RepoPath,
) -> Result<Option<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's file"))?;
    let file = file_in(&mut read, snapshot, path).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's file"))?;
    Ok(file)
}

async fn file_in(
    conn: &mut SqliteConnection,
    snapshot: &SnapshotId,
    path: &RepoPath,
) -> Result<Option<FileChange>> {
    sqlx::query(concat!(
        file_select!(),
        " WHERE snapshot_id = ? AND path = ?"
    ))
    .bind(snapshot.as_str())
    .bind(path.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's file"))?
    .as_ref()
    .map(file_from_row)
    .transpose()
}

/// The file of a round whose version on `side` is under `path`: for the base
/// side of a renamed or copied file, the name it had. `None` when the round
/// lists no such file.
pub async fn snapshot_file_on(
    db: &Database,
    snapshot: &SnapshotId,
    path: &RepoPath,
    side: Side,
) -> Result<Option<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's file"))?;
    let query = match side {
        Side::Head => sqlx::query(concat!(
            file_select!(),
            " WHERE snapshot_id = ? AND path = ? ORDER BY position LIMIT 1"
        )),
        Side::Base => sqlx::query(concat!(
            file_select!(),
            " WHERE snapshot_id = ? AND COALESCE(old_path, path) = ? ORDER BY position LIMIT 1"
        )),
    };
    let row = query
        .bind(snapshot.as_str())
        .bind(path.as_str())
        .fetch_optional(&mut *read)
        .await
        .map_err(db_error("read the review's file"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's file"))?;
    row.as_ref().map(file_from_row).transpose()
}

async fn snapshot_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotRecord>> {
    sqlx::query(concat!(
        snapshot_select!(),
        " WHERE review_id = ? AND id = ?"
    ))
    .bind(review.as_str())
    .bind(snapshot.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's round"))?
    .as_ref()
    .map(snapshot_from_row)
    .transpose()
}

async fn files_in(conn: &mut SqliteConnection, snapshot: &SnapshotId) -> Result<Vec<FileChange>> {
    sqlx::query(concat!(
        file_select!(),
        " WHERE snapshot_id = ? ORDER BY position"
    ))
    .bind(snapshot.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("read the review's files"))?
    .iter()
    .map(file_from_row)
    .collect()
}

async fn marks_in(conn: &mut SqliteConnection, review: &ReviewId) -> Result<Vec<Mark>> {
    sqlx::query("SELECT path, viewed_blob, viewed_at FROM git_review_marks WHERE review_id = ?")
        .bind(review.as_str())
        .fetch_all(&mut *conn)
        .await
        .map_err(db_error("read the review's marks"))?
        .iter()
        .map(|row| -> Result<Mark> {
            Ok(Mark {
                path: RepoPath::parse(&text(row, "path")?).map_err(bad_mark)?,
                blob: BlobId::parse(&text(row, "viewed_blob")?).map_err(bad_mark)?,
                viewed_at: integer(row, "viewed_at")?,
            })
        })
        .collect()
}

fn bad_review(error: impl std::fmt::Display) -> AppError {
    unreadable("review", error)
}

fn bad_round(error: impl std::fmt::Display) -> AppError {
    unreadable("round", error)
}

fn bad_file(error: impl std::fmt::Display) -> AppError {
    unreadable("file", error)
}

fn bad_mark(error: impl std::fmt::Display) -> AppError {
    unreadable("mark", error)
}

fn review_from_row(row: &SqliteRow) -> Result<ReviewRecord> {
    Ok(ReviewRecord {
        id: ReviewId::parse(&text(row, "r_id")?).map_err(bad_review)?,
        root: optional_text(row, "r_root")?,
        title: text(row, "r_title")?,
        comparison: comparison_from_json(&text(row, "r_comparison")?)?,
        state: ReviewState::parse(&text(row, "r_state")?).map_err(bad_review)?,
        created_at: integer(row, "r_created_at")?,
        updated_at: integer(row, "r_updated_at")?,
    })
}

fn snapshot_from_row(row: &SqliteRow) -> Result<SnapshotRecord> {
    let commit = |column: &str| -> Result<Option<CommitId>> {
        optional_text(row, column)?
            .map(|id| CommitId::parse(&id))
            .transpose()
            .map_err(bad_round)
    };
    Ok(SnapshotRecord {
        id: SnapshotId::parse(&text(row, "id")?).map_err(bad_round)?,
        review_id: ReviewId::parse(&text(row, "review_id")?).map_err(bad_round)?,
        sequence: count(row, "sequence")?,
        base_commit: commit("base_commit")?,
        merge_base: commit("merge_base")?,
        head_kind: HeadKind::parse(&text(row, "head_kind")?).map_err(bad_round)?,
        head_commit: commit("head_commit")?,
        fingerprint: text(row, "fingerprint")?,
        truncated: flag(row, "truncated")?,
        created_at: integer(row, "created_at")?,
    })
}

fn file_from_row(row: &SqliteRow) -> Result<FileChange> {
    let path = RepoPath::parse(&text(row, "path")?).map_err(bad_file)?;
    let similarity = optional_count(row, "similarity")?
        .map(u8::try_from)
        .transpose()
        .map_err(bad_file)?;
    let status = ChangeStatus::from_kind(
        ChangeKind::parse(&text(row, "status")?).map_err(bad_file)?,
        similarity,
    )
    .map_err(bad_file)?;
    let stats = match (
        optional_count(row, "added")?,
        optional_count(row, "removed")?,
    ) {
        (Some(added), Some(removed)) => Some(LineStats { added, removed }),
        _ => None,
    };
    Ok(FileChange {
        language: language_for(path.as_str()),
        old_path: optional_text(row, "old_path")?
            .map(|old| RepoPath::parse(&old))
            .transpose()
            .map_err(bad_file)?,
        status,
        old: blob_side(row, "old")?,
        new: blob_side(row, "new")?,
        stats,
        whitespace_only: optional_integer(row, "whitespace_only")?.map(|value| value != 0),
        binary: flag(row, "binary")?,
        generated: optional_text(row, "generated")?
            .map(|reason| GeneratedReason::parse(&reason))
            .transpose()
            .map_err(bad_file)?,
        path,
    })
}

/// One side of a file, from its `<side>_blob`, `<side>_mode` and
/// `<side>_size` columns.
fn blob_side(row: &SqliteRow, side: &str) -> Result<Option<BlobRef>> {
    let Some(id) = optional_text(row, &format!("{side}_blob"))? else {
        return Ok(None);
    };
    let mode = optional_text(row, &format!("{side}_mode"))?
        .ok_or_else(|| bad_file(format!("a {side} blob without its mode")))?;
    let size = optional_integer(row, &format!("{side}_size"))?
        .map(u64::try_from)
        .transpose()
        .map_err(bad_file)?;
    Ok(Some(BlobRef {
        id: BlobId::parse(&id).map_err(bad_file)?,
        mode: FileMode::parse_octal(&mode).map_err(bad_file)?,
        size,
    }))
}
