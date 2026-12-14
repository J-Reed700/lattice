//! The text of versions git does not keep (design §8.1, §8.2).
//!
//! `keep_in` runs inside the unit of work that writes a round, so a round and
//! the versions it kept land together or not at all. The rule for what a review
//! drops when it holds too much is `kept::eviction`; this gathers what it needs
//! to weigh (sizes, ages, which versions a discussion is anchored to and which
//! a comparison of the latest round's files can use) and carries out its
//! answer.

use super::records::comparison_from_json;
use super::{bind_size, db_error, integer, text};
use crate::features::git_review::errors::unreadable;
use crate::features::git_review::kept::{eviction_protecting, Held, KeptBlob, KeptTexts};
use lattice_core::domain::git_review::{BlobId, ReviewId, SnapshotId};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to keep a version of a file: {error}"))
}

/// Keeps `blobs` for the review and drops what its bound `cap` no longer has
/// room for. `latest` is the round being written: a version is needed while
/// some round listed it for a file that this round lists too, since that is a
/// comparison a person can still ask for.
///
/// For non-Git reviews (documents and git-less folders), blobs referenced by
/// the active round or Round 1 baseline have no Git object database fallback,
/// so they are protected from eviction.
pub(super) async fn keep_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    latest: &SnapshotId,
    blobs: &[KeptBlob],
    cap: u64,
    now: i64,
) -> Result<()> {
    for blob in blobs {
        sqlx::query(
            "INSERT INTO git_review_kept_blobs (review_id, blob, text, size, kept_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(review_id, blob) DO UPDATE SET kept_at = excluded.kept_at",
        )
        .bind(review.as_str())
        .bind(blob.id.as_str())
        .bind(&blob.text)
        .bind(bind_size(
            u64::try_from(blob.text.len()).unwrap_or(u64::MAX),
        ))
        .bind(now)
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    }
    let protected = protected_non_git_blobs_in(tx, review, latest).await?;
    let held = held_in(tx, review, latest, &protected).await?;
    for blob in eviction_protecting(&held, &protected, cap) {
        sqlx::query("DELETE FROM git_review_kept_blobs WHERE review_id = ? AND blob = ?")
            .bind(review.as_str())
            .bind(blob.as_str())
            .execute(&mut **tx)
            .await
            .map_err(save_error)?;
    }
    Ok(())
}

/// Blobs referenced by the active round or Round 1 baseline of a non-Git
/// review. Empty for Git / change-request reviews.
async fn protected_non_git_blobs_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    latest: &SnapshotId,
) -> Result<HashSet<BlobId>> {
    let comparison_json: Option<String> =
        sqlx::query_scalar("SELECT comparison_json FROM git_reviews WHERE id = ?")
            .bind(review.as_str())
            .fetch_optional(&mut **tx)
            .await
            .map_err(save_error)?;
    let is_non_git = match comparison_json {
        Some(json) => !comparison_from_json(&json)?.is_git(),
        None => false,
    };
    if !is_non_git {
        return Ok(HashSet::new());
    }
    let raw: Vec<String> = sqlx::query_scalar(
        "SELECT f.new_blob FROM git_review_files f
         JOIN git_review_snapshots s ON s.id = f.snapshot_id
         WHERE s.review_id = ?1 AND f.new_blob IS NOT NULL
           AND (
             s.id = ?2
             OR s.sequence = COALESCE(
               (SELECT MAX(sequence) FROM git_review_snapshots
                WHERE review_id = ?1 AND fingerprint LIKE 'folder-base:%'),
               1
             )
           )
         UNION
         SELECT f.old_blob FROM git_review_files f
         JOIN git_review_snapshots s ON s.id = f.snapshot_id
         WHERE s.review_id = ?1 AND f.old_blob IS NOT NULL
           AND (
             s.id = ?2
             OR s.sequence = COALESCE(
               (SELECT MAX(sequence) FROM git_review_snapshots
                WHERE review_id = ?1 AND fingerprint LIKE 'folder-base:%'),
               1
             )
           )",
    )
    .bind(review.as_str())
    .bind(latest.as_str())
    .fetch_all(&mut **tx)
    .await
    .map_err(save_error)?;
    raw.into_iter()
        .map(|id| BlobId::parse(&id).map_err(|error| unreadable("kept version", error)))
        .collect()
}

/// Everything the review has kept, weighed.
async fn held_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    latest: &SnapshotId,
    protected: &HashSet<BlobId>,
) -> Result<Vec<Held>> {
    let rows =
        sqlx::query("SELECT blob, size, kept_at FROM git_review_kept_blobs WHERE review_id = ?")
            .bind(review.as_str())
            .fetch_all(&mut **tx)
            .await
            .map_err(save_error)?;
    let anchored: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT json_extract(anchor_json, '$.blob') FROM git_review_discussions
         WHERE review_id = ? AND json_extract(anchor_json, '$.blob') IS NOT NULL",
    )
    .bind(review.as_str())
    .fetch_all(&mut **tx)
    .await
    .map_err(save_error)?;
    let needed: Vec<String> = sqlx::query_scalar(
        "SELECT f.new_blob FROM git_review_files f
         JOIN git_review_snapshots s ON s.id = f.snapshot_id
         WHERE s.review_id = ?1 AND f.new_blob IS NOT NULL
           AND f.path IN (SELECT path FROM git_review_files WHERE snapshot_id = ?2)
         UNION
         SELECT f.old_blob FROM git_review_files f
         JOIN git_review_snapshots s ON s.id = f.snapshot_id
         WHERE s.review_id = ?1 AND f.old_blob IS NOT NULL
           AND f.path IN (SELECT path FROM git_review_files WHERE snapshot_id = ?2)",
    )
    .bind(review.as_str())
    .bind(latest.as_str())
    .fetch_all(&mut **tx)
    .await
    .map_err(save_error)?;
    let anchored: HashSet<String> = anchored.into_iter().collect();
    let needed: HashSet<String> = needed.into_iter().collect();
    rows.iter()
        .map(|row| -> Result<Held> {
            let id = text(row, "blob")?;
            let blob = BlobId::parse(&id).map_err(|error| unreadable("kept version", error))?;
            Ok(Held {
                needed: needed.contains(&id) || protected.contains(&blob),
                blob,
                size: u64::try_from(integer(row, "size")?).unwrap_or(u64::MAX),
                kept_at: integer(row, "kept_at")?,
                anchored: anchored.contains(&id),
            })
        })
        .collect()
}

/// The kept text of each of `ids` that the review kept.
pub async fn kept_texts(db: &Database, review: &ReviewId, ids: &[BlobId]) -> Result<KeptTexts> {
    if ids.is_empty() {
        return Ok(KeptTexts::default());
    }
    let wanted = serde_json::to_string(&ids.iter().map(BlobId::as_str).collect::<Vec<_>>())
        .map_err(|error| {
            AppError::InternalError(format!("Could not list kept versions: {error}"))
        })?;
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the kept versions"))?;
    let rows = sqlx::query(
        "SELECT blob, text FROM git_review_kept_blobs
         WHERE review_id = ?1 AND blob IN (SELECT value FROM json_each(?2))",
    )
    .bind(review.as_str())
    .bind(wanted)
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the kept versions"))?;
    read.commit()
        .await
        .map_err(db_error("read the kept versions"))?;
    let mut texts = KeptTexts::default();
    for row in &rows {
        let id = BlobId::parse(&text(row, "blob")?)
            .map_err(|error| unreadable("kept version", error))?;
        texts.insert(id, text(row, "text")?);
    }
    Ok(texts)
}
