//! What Review keeps per repository (design §8.1, `git_review_repositories`):
//! the branch a `branch` review compares against when none is named, the
//! paths that count as generated there, and the preset its filter bar used
//! last.

use super::records::{globs_from_json, globs_to_json};
use super::{db_error, optional_text, text};
use crate::features::git_review::errors::{preset_not_found, unreadable};
use lattice_core::domain::git_review::filter::GlobPattern;
use lattice_core::domain::git_review::{PresetId, RevSpec};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySettings {
    /// The canonical worktree root.
    pub root: String,
    /// Overrides the detected default branch.
    pub default_base: Option<RevSpec>,
    pub generated_globs: Vec<GlobPattern>,
    /// A preset the repository can list: its own, or a shared one.
    pub last_preset: Option<PresetId>,
}

impl RepositorySettings {
    /// What a repository has before anything is saved for it.
    pub fn unset(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            default_base: None,
            generated_globs: Vec::new(),
            last_preset: None,
        }
    }
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!(
        "Failed to save the repository's review settings: {error}"
    ))
}

/// The repository's settings; `None` when nothing was ever saved for it.
pub async fn read_settings(db: &Database, root: &str) -> Result<Option<RepositorySettings>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the repository's review settings"))?;
    let row = sqlx::query(
        "SELECT root, default_base, generated_globs_json, last_preset_id
         FROM git_review_repositories WHERE root = ?",
    )
    .bind(root)
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the repository's review settings"))?;
    read.commit()
        .await
        .map_err(db_error("read the repository's review settings"))?;
    let bad = |error| unreadable("repository settings", error);
    row.as_ref()
        .map(|row| -> Result<RepositorySettings> {
            Ok(RepositorySettings {
                root: text(row, "root")?,
                default_base: optional_text(row, "default_base")?
                    .map(|base| RevSpec::parse(&base))
                    .transpose()
                    .map_err(bad)?,
                generated_globs: globs_from_json(&text(row, "generated_globs_json")?)?,
                last_preset: optional_text(row, "last_preset_id")?
                    .map(|id| PresetId::parse(&id))
                    .transpose()
                    .map_err(bad)?,
            })
        })
        .transpose()
}

/// Saves the repository's settings. The last preset must be one its list
/// shows, or the save is refused and nothing changes.
pub async fn save_settings(db: &Database, settings: &RepositorySettings, now: i64) -> Result<()> {
    let globs = globs_to_json(&settings.generated_globs)?;
    let mut tx = db.begin_write().await.map_err(save_error)?;
    if let Some(preset) = &settings.last_preset {
        let listed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM git_review_presets WHERE id = ? AND (root IS NULL OR root = ?)",
        )
        .bind(preset.as_str())
        .bind(&settings.root)
        .fetch_one(&mut *tx)
        .await
        .map_err(save_error)?;
        if listed == 0 {
            return Err(preset_not_found());
        }
    }
    sqlx::query(
        "INSERT INTO git_review_repositories
            (root, default_base, generated_globs_json, last_preset_id, updated_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(root) DO UPDATE SET
            default_base = excluded.default_base,
            generated_globs_json = excluded.generated_globs_json,
            last_preset_id = excluded.last_preset_id,
            updated_at = excluded.updated_at",
    )
    .bind(&settings.root)
    .bind(settings.default_base.as_ref().map(RevSpec::as_str))
    .bind(globs)
    .bind(settings.last_preset.as_ref().map(PresetId::as_str))
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}
