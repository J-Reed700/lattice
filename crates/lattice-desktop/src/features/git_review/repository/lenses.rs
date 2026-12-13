//! Saved reusable review lenses (`review_lenses`) and per-review lens
//! updates (`git_reviews.lens_json`).
//!
//! All writes run inside `begin_write()` via `&mut WriteTx`.

use super::records::lens_to_json;
use super::{count, db_error, integer, text};
use crate::features::git_review::errors::{lens_not_found, review_not_found, unreadable};
use lattice_core::domain::git_review::{ReviewId, ReviewLens, ReviewLensId, ReviewLensKind};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;
use sqlx::SqliteConnection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReviewLensRecord {
    pub id: ReviewLensId,
    pub name: String,
    pub kind: ReviewLensKind,
    pub rubric: String,
    pub position: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the review lens: {error}"))
}

/// Every saved reusable review lens, in display order.
pub async fn list_lenses(db: &Database) -> Result<Vec<SavedReviewLensRecord>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the review lenses"))?;
    let lenses = lenses_in(&mut read).await?;
    read.commit()
        .await
        .map_err(db_error("list the review lenses"))?;
    Ok(lenses)
}

async fn lenses_in(conn: &mut SqliteConnection) -> Result<Vec<SavedReviewLensRecord>> {
    sqlx::query(
        "SELECT id, name, kind, rubric, position, created_at, updated_at
         FROM review_lenses
         ORDER BY position, created_at, id",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("list the review lenses"))?
    .iter()
    .map(lens_from_row)
    .collect()
}

fn lens_from_row(row: &SqliteRow) -> Result<SavedReviewLensRecord> {
    let bad = |error| unreadable("review lens", error);
    Ok(SavedReviewLensRecord {
        id: ReviewLensId::parse(&text(row, "id")?).map_err(bad)?,
        name: text(row, "name")?,
        kind: ReviewLensKind::parse(&text(row, "kind")?).map_err(bad)?,
        rubric: text(row, "rubric")?,
        position: count(row, "position")?,
        created_at: integer(row, "created_at")?,
        updated_at: integer(row, "updated_at")?,
    })
}

/// Inserts a new saved lens at the end of the list (or at `position` when
/// given), or updates an existing saved lens by `id` while preserving its
/// original `created_at` and (when `position` is `None`) its existing order.
pub async fn save_lens(
    db: &Database,
    id: &ReviewLensId,
    name: &str,
    kind: ReviewLensKind,
    rubric: &str,
    position: Option<u32>,
    now: i64,
) -> Result<SavedReviewLensRecord> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let record = save_lens_in(&mut tx, id, name, kind, rubric, position, now).await?;
    tx.commit().await.map_err(save_error)?;
    Ok(record)
}

async fn save_lens_in(
    tx: &mut WriteTx,
    id: &ReviewLensId,
    name: &str,
    kind: ReviewLensKind,
    rubric: &str,
    position: Option<u32>,
    now: i64,
) -> Result<SavedReviewLensRecord> {
    let existing: Option<(i64, i64)> =
        sqlx::query_as("SELECT position, created_at FROM review_lenses WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&mut **tx)
            .await
            .map_err(save_error)?;

    let (stored_position, created_at) = match existing {
        Some((old_position, old_created_at)) => {
            let next_position = position.map(i64::from).unwrap_or(old_position);
            sqlx::query(
                "UPDATE review_lenses
                 SET name = ?, kind = ?, rubric = ?, position = ?, updated_at = ?
                 WHERE id = ?",
            )
            .bind(name)
            .bind(kind.as_str())
            .bind(rubric)
            .bind(next_position)
            .bind(now)
            .bind(id.as_str())
            .execute(&mut **tx)
            .await
            .map_err(save_error)?;
            (next_position, old_created_at)
        }
        None => {
            let next_position = match position {
                Some(explicit) => i64::from(explicit),
                None => sqlx::query_scalar::<_, i64>(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM review_lenses",
                )
                .fetch_one(&mut **tx)
                .await
                .map_err(save_error)?,
            };
            sqlx::query(
                "INSERT INTO review_lenses
                    (id, name, kind, rubric, position, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id.as_str())
            .bind(name)
            .bind(kind.as_str())
            .bind(rubric)
            .bind(next_position)
            .bind(now)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(save_error)?;
            (next_position, now)
        }
    };

    Ok(SavedReviewLensRecord {
        id: id.clone(),
        name: name.to_owned(),
        kind,
        rubric: rubric.to_owned(),
        position: u32::try_from(stored_position).unwrap_or(u32::MAX),
        created_at,
        updated_at: now,
    })
}

/// Deletes a saved reusable review lens.
pub async fn delete_lens(db: &Database, id: &ReviewLensId) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    delete_lens_in(&mut tx, id).await?;
    tx.commit().await.map_err(save_error)
}

async fn delete_lens_in(tx: &mut WriteTx, id: &ReviewLensId) -> Result<()> {
    let result = sqlx::query("DELETE FROM review_lenses WHERE id = ?")
        .bind(id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(lens_not_found());
    }
    Ok(())
}

/// Updates the lens attached to a review and marks the review updated.
pub async fn update_review_lens(
    db: &Database,
    id: &ReviewId,
    lens: &ReviewLens,
    now: i64,
) -> Result<()> {
    lens.validate()?;
    let encoded = lens_to_json(lens)?;
    let mut tx = db.begin_write().await.map_err(save_error)?;
    update_review_lens_in(&mut tx, id, &encoded, now).await?;
    tx.commit().await.map_err(save_error)
}

async fn update_review_lens_in(
    tx: &mut WriteTx,
    id: &ReviewId,
    lens_json: &str,
    now: i64,
) -> Result<()> {
    let result = sqlx::query("UPDATE git_reviews SET lens_json = ?, updated_at = ? WHERE id = ?")
        .bind(lens_json)
        .bind(now)
        .bind(id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(review_not_found());
    }
    Ok(())
}
