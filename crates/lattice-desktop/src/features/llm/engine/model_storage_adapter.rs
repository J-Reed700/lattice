//! Model storage adapter implementation.
//!
//! Production adapter using filesystem for model storage.

use crate::infrastructure::adapters::fs::model_paths::ModelPaths;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lattice_core::application::ports::model_storage::{DownloadedModel, ModelStoragePort};
use lattice_core::domain::models::validation::ModelFileValidator;
use lattice_core::domain::ports::file_access::{ChecksumService, FileSystemAccess};
use lattice_core::shared::error::AppError;
use lattice_core::shared::runtime::try_blocking;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Filesystem-based model storage.
///
/// Stores models in `~/.cache/lattice/models/` directory (unified location).
/// Each model is stored in its own subdirectory.
pub struct FilesystemModelStorage {
    models_dir: PathBuf,
    validator: ModelFileValidator,
}

impl FilesystemModelStorage {
    /// Create a new filesystem model storage.
    ///
    /// Uses unified path: `~/.cache/lattice/models/`
    /// Creates the directory if it doesn't exist.
    pub fn new(
        checksum_service: Arc<dyn ChecksumService>,
        file_system_access: Arc<dyn FileSystemAccess>,
    ) -> Result<Self, AppError> {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map_err(|_| AppError::InvalidConfig("Cannot determine home directory".into()))?;

        let mut models_dir = PathBuf::from(home);
        models_dir.push(".cache");
        models_dir.push("lattice");
        models_dir.push("models");

        std::fs::create_dir_all(&models_dir)?;

        Ok(Self {
            models_dir,
            validator: ModelFileValidator::new(checksum_service, file_system_access),
        })
    }
}

/// Calculate total size of a model directory in bytes, following valid symlinks
/// (consistent with `list_models`) while tracking canonical directory paths to
/// guard against symlink cycles.
fn dir_size_bytes(path: &Path) -> Result<u64, AppError> {
    let mut visited = HashSet::new();
    dir_size_bytes_inner(path, &mut visited)
}

fn dir_size_bytes_inner(path: &Path, visited: &mut HashSet<PathBuf>) -> Result<u64, AppError> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err.into()),
    };

    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Ok(0);
    }

    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical) {
        return Ok(0);
    }

    let mut total_bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if let Ok(entry_meta) = std::fs::metadata(&entry_path) {
                if entry_meta.is_file() {
                    total_bytes += entry_meta.len();
                } else if entry_meta.is_dir() {
                    total_bytes += dir_size_bytes_inner(&entry_path, visited)?;
                }
            }
        }
    }

    Ok(total_bytes)
}

/// Get the last modified time of a directory.
fn modified_time(path: &Path) -> Result<DateTime<Utc>, AppError> {
    let metadata = std::fs::metadata(path)?;
    let modified = metadata.modified()?;
    Ok(modified.into())
}

#[async_trait]
impl ModelStoragePort for FilesystemModelStorage {
    async fn list_models(&self) -> Result<Vec<DownloadedModel>, AppError> {
        let models_dir = self.models_dir.clone();
        try_blocking("model list", move || {
            let mut models = Vec::new();
            if !models_dir.exists() {
                return Ok(models);
            }
            let entries = std::fs::read_dir(&models_dir)?;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
                        let model_id = file_name.to_string();
                        let size_bytes = dir_size_bytes(&path)?;
                        let downloaded_at = modified_time(&path)?;

                        models.push(DownloadedModel {
                            model_id,
                            path,
                            size_bytes,
                            downloaded_at,
                        });
                    }
                }
            }
            Ok(models)
        })
        .await
    }

    async fn is_model_downloaded(&self, model_id: &str) -> Result<bool, AppError> {
        let paths = ModelPaths::new(model_id)?;

        Ok(self
            .validator
            .has_valid_model_files(paths.unified_path())
            .await)
    }

    async fn get_model_path(&self, model_id: &str) -> Result<PathBuf, AppError> {
        let paths = ModelPaths::new(model_id)?;

        if self
            .validator
            .has_valid_model_files(paths.unified_path())
            .await
        {
            return Ok(paths.unified_path().to_path_buf());
        }

        Err(AppError::NotFound(format!("Model not found: {}", model_id)))
    }

    async fn delete_model(&self, model_id: &str) -> Result<(), AppError> {
        let paths = ModelPaths::new(model_id)?;
        let target = paths.unified_path().to_path_buf();
        let model_id = model_id.to_owned();

        try_blocking("model delete", move || {
            if target.exists() {
                std::fs::remove_dir_all(&target)?;
                return Ok(());
            }
            Err(AppError::NotFound(format!("Model not found: {}", model_id)))
        })
        .await
    }
}
