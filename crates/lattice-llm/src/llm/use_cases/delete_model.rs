//! Deletes a downloaded model's database row and files. The `models` table
//! decides whether a model exists; file deletion is best-effort, so files
//! removed outside the app never make a model undeletable.

use crate::llm::dto::{DeleteModelRequestDto, DeleteModelResponseDto};
use lattice_core::application::ports::model_storage::ModelStoragePort;
use lattice_core::domain::models::curated::get_all_curated_models;
use lattice_core::domain::repositories::downloaded_model_repository::DownloadedModelRepository;
use lattice_core::shared::error::AppError;
use lattice_core::shared::path_safety::single_file_name;
use std::sync::Arc;
use tracing::{info, warn};

pub struct DeleteModelUseCase {
    storage: Arc<dyn ModelStoragePort>,
    repository: Arc<dyn DownloadedModelRepository>,
}

impl DeleteModelUseCase {
    /// Create a new DeleteModelUseCase with both filesystem and database deletion
    pub fn new(
        storage: Arc<dyn ModelStoragePort>,
        repository: Arc<dyn DownloadedModelRepository>,
    ) -> Self {
        Self {
            storage,
            repository,
        }
    }

    pub async fn execute(
        &self,
        request: DeleteModelRequestDto,
    ) -> Result<DeleteModelResponseDto, AppError> {
        // WHY: DB is SSOT for "does this model exist". We MUST source size and
        // existence from the DB row first, then delete files best-effort, then
        // delete the DB row authoritatively. Reversing this order (FS-first)
        // strands DB rows when files were removed out-of-band (e.g. via Finder).
        let model_id = &request.model_id;

        if model_id.is_empty() {
            return Err(AppError::InvalidInput("Model ID cannot be empty".into()));
        }

        self.execute_db_ssot(model_id).await
    }

    /// DB-as-SSOT deletion path.
    ///
    /// 1. Source the model from the DB; NotFound iff the DB row is absent.
    /// 2. Delete files best-effort (NotFound errors logged and ignored).
    /// 3. Delete the DB row authoritatively (errors propagate).
    async fn execute_db_ssot(&self, model_id: &str) -> Result<DeleteModelResponseDto, AppError> {
        let repository = self.repository.as_ref();
        let downloaded = repository
            .find_by_model_id(model_id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Model {} is not registered", model_id)))?;

        let size_bytes = downloaded.file_size_bytes();
        let freed_space_gb = size_bytes as f64 / 1_000_000_000.0;

        Self::delete_files_best_effort(self.storage.as_ref(), model_id).await?;

        repository.delete(model_id).await?;
        info!(
            model_id = %model_id,
            "Deleted model from database (DB-as-SSOT path)"
        );

        Ok(DeleteModelResponseDto {
            success: true,
            freed_space_gb,
        })
    }

    /// Delete model files best-effort.
    ///
    /// - NotFound errors (file already removed out-of-band) are logged and ignored.
    /// - Other errors (Permission, etc.) propagate.
    /// - Path-traversal validation on filenames remains intact (CWE-22).
    /// - Empty-directory cleanup remains best-effort (errors propagate to surface
    ///   real I/O issues but a missing directory is tolerated upstream).
    async fn delete_files_best_effort(
        storage: &dyn ModelStoragePort,
        model_id: &str,
    ) -> Result<(), AppError> {
        let curated_models = get_all_curated_models();
        let curated_model = curated_models.iter().find(|m| m.id == *model_id);

        if let Some(model_meta) = curated_model {
            if !model_meta.files.is_empty() {
                info!(
                    model_id = %model_id,
                    file_count = model_meta.files.len(),
                    "Deleting multi-file model (best-effort FS)"
                );

                // Resolve model path; if missing on disk, skip FS deletion entirely.
                let model_path = match storage.get_model_path(model_id).await {
                    Ok(path) => path,
                    Err(AppError::NotFound(msg)) => {
                        warn!(
                            model_id = %model_id,
                            error = %msg,
                            "Model path not found on disk; skipping filesystem deletion"
                        );
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                };

                // Validate all filenames first (security check - prevents CWE-22 path traversal)
                for file in &model_meta.files {
                    if let Err(reason) = single_file_name(&file.filename) {
                        return Err(AppError::InvalidInput(format!(
                            "Invalid filename: not a single plain file name ({reason}): {}",
                            file.filename
                        )));
                    }
                }

                // Now safe to delete files (best-effort: NotFound is logged, others propagate)
                for file in &model_meta.files {
                    let file_path = model_path.join(&file.filename);
                    match tokio::fs::remove_file(&file_path).await {
                        Ok(()) => {
                            info!(file = %file.filename, "Deleted model file");
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            warn!(
                                file = %file.filename,
                                path = %file_path.display(),
                                "Model file already missing on disk; ignoring"
                            );
                        }
                        Err(e) => {
                            return Err(AppError::FileSystem(format!(
                                "Failed to delete {} at {}: {}",
                                file.filename,
                                file_path.display(),
                                e
                            )));
                        }
                    }
                }

                // Try to remove directory if empty (best-effort: missing dir is tolerated)
                // repository-barrier-allow: cleaning up the model's own directory after deletion, not a state query.
                match tokio::fs::read_dir(&model_path).await {
                    Ok(mut entries) => {
                        let next = entries.next_entry().await.map_err(|e| {
                            AppError::FileSystem(format!("Failed to check directory: {}", e))
                        })?;
                        if next.is_none() {
                            match tokio::fs::remove_dir(&model_path).await {
                                Ok(()) => info!("Removed empty model directory"),
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                    warn!(
                                        path = %model_path.display(),
                                        "Model directory already removed; ignoring"
                                    );
                                }
                                Err(e) => {
                                    return Err(AppError::FileSystem(format!(
                                        "Failed to remove directory: {}",
                                        e
                                    )));
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        warn!(
                            path = %model_path.display(),
                            "Model directory already removed; ignoring"
                        );
                    }
                    Err(e) => {
                        return Err(AppError::FileSystem(format!(
                            "Failed to read directory: {}",
                            e
                        )));
                    }
                }
            } else {
                // Single-file model - delegate to storage, tolerating NotFound
                match storage.delete_model(model_id).await {
                    Ok(()) => {}
                    Err(AppError::NotFound(msg)) => {
                        warn!(
                            model_id = %model_id,
                            error = %msg,
                            "Storage reports model already missing; ignoring"
                        );
                    }
                    Err(e) => return Err(e),
                }
            }
        } else {
            // Not a curated model - delegate to storage, tolerating NotFound
            match storage.delete_model(model_id).await {
                Ok(()) => {}
                Err(AppError::NotFound(msg)) => {
                    warn!(
                        model_id = %model_id,
                        error = %msg,
                        "Storage reports model already missing; ignoring"
                    );
                }
                Err(e) => return Err(e),
            }
        }

        Ok(())
    }
}
