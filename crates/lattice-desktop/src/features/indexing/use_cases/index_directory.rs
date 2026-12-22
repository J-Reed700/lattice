//! # Index Directory Use Case
//!
//! Imports the files of a folder the user picked: finds the ones that belong
//! in the library, indexes each, and reports what came of them.

use std::path::PathBuf;
use std::sync::Arc;

use crate::features::indexing::dto::{IndexDirectoryRequestDto, IndexDirectoryResponseDto};
use crate::features::indexing::folder_files::FolderFiles;
use crate::features::indexing::use_cases::index_runs::IndexRuns;
use lattice_core::shared::error::{AppError, Result};

pub struct IndexDirectoryUseCase {
    runs: Arc<IndexRuns>,
}

impl IndexDirectoryUseCase {
    pub fn new(runs: Arc<IndexRuns>) -> Self {
        Self { runs }
    }

    /// Execute directory indexing, skipping what `exclude_patterns`
    /// (`settings.indexing.exclude_patterns`) match.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Directory path is invalid
    /// - Directory cannot be read
    /// - Permissions are insufficient
    ///
    /// Note: Individual file failures are collected in the response,
    /// not returned as errors (allows partial success).
    pub async fn execute(
        &self,
        request: IndexDirectoryRequestDto,
        exclude_patterns: Vec<String>,
    ) -> Result<IndexDirectoryResponseDto> {
        let run = self.runs.begin_import().await;

        // A big tree is a lot of blocking stat calls; keep them off the async
        // workers that chat and search share.
        let folder = FolderFiles::new(
            PathBuf::from(&request.path),
            request.recursive,
            request.include_extensions,
            &exclude_patterns,
        );
        let found = tokio::task::spawn_blocking(move || folder.all())
            .await
            .map_err(|error| AppError::Other(format!("Directory scan task failed: {error}")))
            .and_then(|found| found);
        let files = match found {
            Ok(files) => files,
            Err(error) => {
                run.fail(&error);
                return Err(error);
            }
        };
        run.set_total(files.len());

        let mut outcome = IndexDirectoryResponseDto {
            files_indexed: 0,
            files_failed: 0,
            total_chunks: 0,
            document_ids: Vec::new(),
            errors: Vec::new(),
        };
        for path in files {
            if !run.may_continue().await {
                tracing::info!(
                    files_indexed = outcome.files_indexed,
                    files_failed = outcome.files_failed,
                    "directory indexing cancelled by user; reporting partial progress"
                );
                break;
            }
            match run.index(&path, &request.chunking_strategy).await {
                Ok(response) => {
                    outcome.files_indexed += 1;
                    outcome.total_chunks += response.chunks_created;
                    outcome.document_ids.push(response.document_id);
                }
                Err(error) => {
                    outcome.files_failed += 1;
                    outcome.errors.push(format!("{}: {error}", path.display()));
                }
            }
        }
        Ok(outcome)
    }
}
