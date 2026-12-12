//! Saved filters (design §8.1, `git_review_presets`).
//!
//! A preset belongs to one repository or, with no root, to every one. Order
//! is one sequence over all presets, so what a repository's list shows (its
//! own and the shared ones) keeps a stable relative order, and reordering in
//! one repository moves only the slots that repository's list occupies.

use super::records::{filter_from_json, filter_to_json};
use super::{count, db_error, text};
use crate::features::git_review::errors::{preset_not_found, unreadable};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::PresetId;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;
use sqlx::SqliteConnection;

#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub id: PresetId,
    /// The repository it belongs to; `None` is every repository.
    pub root: Option<String>,
    pub name: String,
    pub filter: Filter,
    /// Lower comes first.
    pub position: u32,
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the preset: {error}"))
}

/// The presets a repository's list shows: its own and the shared ones, in
/// order. With no `root`, the shared ones alone.
pub async fn list_presets(db: &Database, root: Option<&str>) -> Result<Vec<Preset>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the presets"))?;
    let presets = presets_in(&mut read, root).await?;
    read.commit().await.map_err(db_error("list the presets"))?;
    Ok(presets)
}

async fn presets_in(conn: &mut SqliteConnection, root: Option<&str>) -> Result<Vec<Preset>> {
    sqlx::query(
        "SELECT id, root, name, filter_json, position FROM git_review_presets
         WHERE root IS NULL OR root = ?1 ORDER BY position, created_at, id",
    )
    .bind(root)
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("list the presets"))?
    .iter()
    .map(preset_from_row)
    .collect()
}

fn preset_from_row(row: &SqliteRow) -> Result<Preset> {
    Ok(Preset {
        id: PresetId::parse(&text(row, "id")?).map_err(|error| unreadable("preset", error))?,
        root: super::optional_text(row, "root")?,
        name: text(row, "name")?,
        filter: filter_from_json(&text(row, "filter_json")?)?,
        position: count(row, "position")?,
    })
}

/// Creates the preset at the end of the list, or, when `id` exists, changes
/// its name, filter and root and keeps its place. Returns it as stored. A
/// repository that had it as its last preset and no longer lists it, because
/// it moved to another repository, forgets it.
pub async fn save_preset(
    db: &Database,
    id: &PresetId,
    root: Option<&str>,
    name: &str,
    filter: &Filter,
    now: i64,
) -> Result<Preset> {
    let filter_json = filter_to_json(filter)?;
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT position FROM git_review_presets WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(save_error)?;
    let position = match existing {
        Some(position) => {
            sqlx::query(
                "UPDATE git_review_presets
                 SET root = ?, name = ?, filter_json = ?, updated_at = ? WHERE id = ?",
            )
            .bind(root)
            .bind(name)
            .bind(&filter_json)
            .bind(now)
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(save_error)?;
            // A repository's last preset is one its list shows. Moved to
            // another repository's own list, the preset is no longer in the
            // lists of the rest, which must forget it as a deleted one is.
            sqlx::query(
                "UPDATE git_review_repositories SET last_preset_id = NULL
                 WHERE last_preset_id = ?1 AND ?2 IS NOT NULL AND root != ?2",
            )
            .bind(id.as_str())
            .bind(root)
            .execute(&mut *tx)
            .await
            .map_err(save_error)?;
            position
        }
        None => {
            let next: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM git_review_presets",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(save_error)?;
            sqlx::query(
                "INSERT INTO git_review_presets
                    (id, root, name, filter_json, position, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id.as_str())
            .bind(root)
            .bind(name)
            .bind(&filter_json)
            .bind(next)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(save_error)?;
            next
        }
    };
    tx.commit().await.map_err(save_error)?;
    Ok(Preset {
        id: id.clone(),
        root: root.map(str::to_owned),
        name: name.to_owned(),
        filter: filter.clone(),
        position: u32::try_from(position).unwrap_or(u32::MAX),
    })
}

/// Deletes a preset. A repository whose last-used preset it was forgets it.
pub async fn delete_preset(db: &Database, id: &PresetId) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let result = sqlx::query("DELETE FROM git_review_presets WHERE id = ?")
        .bind(id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(preset_not_found());
    }
    tx.commit().await.map_err(save_error)
}

/// Puts the repository's list in `order`, which must name every preset the
/// list shows exactly once. Each takes one of the positions the list held, so
/// presets of other repositories keep theirs.
pub async fn reorder_presets(db: &Database, root: Option<&str>, order: &[PresetId]) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let shown = presets_in(&mut tx, root).await?;
    let mut wanted: Vec<&str> = order.iter().map(PresetId::as_str).collect();
    let mut have: Vec<&str> = shown.iter().map(|preset| preset.id.as_str()).collect();
    wanted.sort_unstable();
    have.sort_unstable();
    if wanted != have {
        return Err(AppError::InvalidInput(
            "The new order must list every preset once.".to_owned(),
        ));
    }
    let mut slots: Vec<u32> = shown.iter().map(|preset| preset.position).collect();
    slots.sort_unstable();
    for (id, slot) in order.iter().zip(slots) {
        sqlx::query("UPDATE git_review_presets SET position = ? WHERE id = ?")
            .bind(i64::from(slot))
            .bind(id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(save_error)?;
    }
    tx.commit().await.map_err(save_error)
}
