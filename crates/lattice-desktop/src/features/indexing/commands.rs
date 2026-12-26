//! Indexing Command Handlers (DDD Architecture)
//!
//! Thin controllers for document indexing operations following Domain-Driven Design.
//! These commands apply cross-cutting concerns (rate limiting, validation)
//! and delegate business logic to dedicated use cases for testability and separation of concerns.

use crate::features::indexing::dto::{
    ChunkingStrategyDto, IndexDirectoryRequestDto, IndexDirectoryResponseDto, IndexFileRequestDto,
    IndexFileResponseDto, IndexingStatsDto,
};
use crate::features::indexing::engine::IndexingState;
use crate::features::indexing::note_index_sink::{
    EmbeddingReadiness, FileIndexPipeline, NoteRemovalPipeline,
};
use crate::features::indexing::use_cases::IndexRuns;
use crate::infrastructure::security::FileAccessConfig;
use crate::interfaces::di::Container;
use lattice_core::application::ports::document_scope::DocumentScopePort;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::{AppError, Result as AppResult};
use lattice_core::shared::ipc::{ApiResult, ErrorCode};
use std::sync::Arc;

/// The readiness gate every indexing path applies before it embeds anything:
/// the active embedding model must load and report ready. Takes the load
/// result so the command path (the container) and the vault note sink (a
/// composition-root adapter) apply one check with one set of messages.
///
/// Every refusal is `ServiceNotAvailable`, so the command and the sink
/// report the same text for the same cause.
pub(crate) async fn require_embedding_ready(
    loaded: AppResult<Arc<dyn EmbeddingPort>>,
) -> AppResult<()> {
    lattice_core::application::ports::require_loaded_ready(loaded).await
}

async fn ensure_embedding_ready(container: &Container) -> AppResult<()> {
    require_embedding_ready(container.get_or_load_embedding().await).await
}

/// The command path's readiness gate, over the container's embedding runtime.
struct ContainerEmbedding<'a>(&'a Container);

#[async_trait::async_trait]
impl EmbeddingReadiness for ContainerEmbedding<'_> {
    async fn ensure_ready(&self) -> AppResult<()> {
        ensure_embedding_ready(self.0).await
    }
}

pub(crate) use lattice_indexing::ports::{chunk_tokens_for, DEFAULT_CHUNK_TOKENS};

/// The chunk size and file-type filter the user's indexing settings ask for,
/// or the defaults when the settings cannot be read.
async fn indexing_defaults(container: &Container) -> (usize, Option<Vec<String>>) {
    match container.get_settings_use_case().execute().await {
        Ok(settings) => {
            let chunk_tokens = chunk_tokens_for(settings.indexing.chunk_size);
            let include_extensions = if settings.indexing.file_types.is_empty() {
                None
            } else {
                Some(settings.indexing.file_types)
            };
            (chunk_tokens, include_extensions)
        }
        Err(error) => {
            tracing::warn!(
                error = %error,
                "Failed to resolve indexing settings for file plugin; using defaults"
            );
            (DEFAULT_CHUNK_TOKENS, None)
        }
    }
}

/// Index one file with the chunk size the user's settings ask for.
pub async fn index_file_with_settings_impl(
    container: &Container,
    path: String,
    space_id: Option<String>,
) -> ApiResult<IndexFileResponseDto> {
    let (chunk_tokens, _) = indexing_defaults(container).await;
    let request = IndexFileRequestDto {
        path,
        chunking_strategy: ChunkingStrategyDto::Semantic {
            max_tokens: chunk_tokens,
        },
        tags: None,
        metadata: None,
        space_id,
    };
    index_file_impl(container, request).await
}

/// Index a directory with the chunk size and file types the user's settings
/// ask for.
pub async fn index_directory_with_settings_impl(
    container: &Container,
    path: String,
    recursive: bool,
    space_id: Option<String>,
) -> ApiResult<IndexDirectoryResponseDto> {
    let (chunk_tokens, include_extensions) = indexing_defaults(container).await;
    let request = IndexDirectoryRequestDto {
        path,
        recursive,
        chunking_strategy: ChunkingStrategyDto::Semantic {
            max_tokens: chunk_tokens,
        },
        include_extensions,
        space_id,
    };
    index_directory_impl(container, request).await
}

fn normalize_space_id(space_id: Option<&str>) -> Option<String> {
    space_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

async fn ensure_space_exists(scope: &dyn DocumentScopePort, space_id: &str) -> AppResult<()> {
    let exists = scope
        .space_exists(space_id)
        .await
        .map_err(|e| e.with_context(&format!("Failed to verify target space '{}'", space_id)))?;
    if !exists {
        return Err(AppError::NotFound(format!("Space not found: {}", space_id)));
    }
    Ok(())
}

async fn assign_document_memberships(
    scope: &dyn DocumentScopePort,
    document_ids: &[String],
    space_id: &str,
) -> AppResult<()> {
    scope
        .assign_documents(document_ids, space_id)
        .await
        .map_err(|e| {
            e.with_context(&format!(
                "Failed to assign documents to space '{}'",
                space_id
            ))
        })
}

/// Core implementation - Indexes a single file (DDD use case)
pub async fn index_file_impl(
    container: &Container,
    request: IndexFileRequestDto,
) -> ApiResult<IndexFileResponseDto> {
    let requested_space_id = normalize_space_id(request.space_id.as_deref());
    let document_scope = container.document_scope();
    let space = requested_space_id.as_deref().map(|id| SpaceTarget {
        id,
        scope: document_scope.as_ref(),
    });
    let file_access = container.file_access_config();
    let use_case = container.index_file_use_case();
    let indexing = SingleFileIndexing {
        file_access: &file_access,
        embedding: &ContainerEmbedding(container),
        state: container.indexing.indexing_state(),
        runs: Some(container.indexing.index_runs().as_ref()),
        pipeline: use_case.as_ref(),
    };

    match index_single_file(&indexing, space, request).await {
        Ok(response) => {
            if let Some(space_id) = requested_space_id.as_deref() {
                container
                    .hub_spoke_trigger()
                    .on_documents_assigned_to_space(
                        space_id,
                        std::slice::from_ref(&response.document_id),
                    )
                    .await;
            }
            ApiResult::success(response)
        }
        Err(failure) => failure.into_api_result(),
    }
}

/// What the single-file index path touches, named narrowly so the
/// `index_file` command and the vault note sink run one implementation
/// without the sink holding the container.
pub(crate) struct SingleFileIndexing<'a> {
    pub file_access: &'a FileAccessConfig,
    pub embedding: &'a dyn EmbeddingReadiness,
    /// The shared progress state the indexing UI reads.
    pub state: &'a IndexingState,
    /// Shared run coordinator so single-file imports never clobber an active
    /// directory or watched-folder run's progress counters.
    pub runs: Option<&'a IndexRuns>,
    pub pipeline: &'a dyn FileIndexPipeline,
}

/// The space a command-initiated index files its new document into.
pub(crate) struct SpaceTarget<'a> {
    pub id: &'a str,
    pub scope: &'a dyn DocumentScopePort,
}

/// Why the single-file index path stopped: carries the typed [`AppError`] so
/// the IPC boundary preserves [`ErrorCode`] and `sanitize_database_error` while
/// the vault note sink receives the exact underlying error.
pub(crate) struct IndexFileFailure {
    code_override: Option<ErrorCode>,
    pub error: AppError,
}

impl IndexFileFailure {
    fn from_app_error(error: AppError) -> Self {
        Self {
            code_override: None,
            error,
        }
    }

    fn path_validation(message: String) -> Self {
        Self {
            code_override: Some(ErrorCode::InvalidInput),
            error: AppError::Other(message),
        }
    }

    fn into_api_result<T>(self) -> ApiResult<T> {
        match self.code_override {
            Some(code) => ApiResult::error(code, self.error.to_string()),
            None => ApiResult::from_result::<AppError>(Err(self.error)),
        }
    }
}

/// The single-file index path shared by the `index_file` command and the
/// vault note sink: ENTRY/EXIT logs, path and model gates, the shared
/// progress state, the use case, and space membership.
pub(crate) async fn index_single_file(
    indexing: &SingleFileIndexing<'_>,
    space: Option<SpaceTarget<'_>>,
    request: IndexFileRequestDto,
) -> Result<IndexFileResponseDto, IndexFileFailure> {
    tracing::info!(file_path = %request.path, "Command: index_file - ENTRY");

    // 1. Input validation (path safety)
    if let Err(e) = indexing.file_access.validate_path(&request.path) {
        return Err(IndexFileFailure::path_validation(format!(
            "Path validation failed: {}",
            e
        )));
    }

    // 2. Ensure embedding service is loaded before indexing starts.
    // Indexing use cases read from the shared embedding cache.
    if let Err(e) = indexing.embedding.ensure_ready().await {
        return Err(IndexFileFailure::from_app_error(e));
    }

    if let Some(space) = &space {
        if let Err(e) = ensure_space_exists(space.scope, space.id).await {
            return Err(IndexFileFailure::from_app_error(e));
        }
    }

    // 3. Update indexing state for progress tracking only when no batch or
    // watched-folder run holds the progress turn. Holding `_turn` prevents a
    // watched run from racing `IndexingState` while this file is in flight.
    let state = indexing.state;
    let _turn = indexing.runs.and_then(IndexRuns::try_lock_turn);
    let owns_progress = match indexing.runs {
        Some(_) => _turn.is_some(),
        None => !state.get_snapshot().is_active(),
    };
    if owns_progress {
        state.start_scanning();
        state.set_total_files(1);
        state.set_current_file(request.path.clone());
    }

    // 4. Execute use case
    let result = indexing.pipeline.submit(request).await;

    // 5. Handle result and update state
    match result {
        Ok(response) => {
            if let Some(space) = &space {
                if let Err(e) = assign_document_memberships(
                    space.scope,
                    std::slice::from_ref(&response.document_id),
                    space.id,
                )
                .await
                {
                    if owns_progress {
                        state.file_failed();
                        state.error(e.to_string());
                    }
                    tracing::error!(error = %e, space_id = %space.id, document_id = %response.document_id, "Command: index_file - SPACE_ASSIGNMENT_ERROR");
                    return Err(IndexFileFailure::from_app_error(e));
                }
            }

            if owns_progress {
                state.file_processed();
                state.complete();
            }

            tracing::info!(
                document_id = %response.document_id,
                "Command: index_file - EXIT"
            );
            Ok(response)
        }
        Err(e) => {
            if owns_progress {
                state.file_failed();
                state.error(e.to_string());
            }
            tracing::error!(error = %e, "Command: index_file - ERROR");
            Err(IndexFileFailure::from_app_error(e))
        }
    }
}

/// Core implementation - Indexes a directory recursively (DDD use case)
///
/// Indexes all supported files in a directory and optionally all subdirectories.
/// Processes files in batches with progress tracking.
pub async fn index_directory_impl(
    container: &Container,
    request: IndexDirectoryRequestDto,
) -> ApiResult<IndexDirectoryResponseDto> {
    let requested_space_id = normalize_space_id(request.space_id.as_deref());

    // 1. Input validation
    if let Err(e) = container.file_access_config().validate_path(&request.path) {
        return ApiResult::error(
            ErrorCode::InvalidInput,
            format!("Path validation failed: {}", e),
        );
    }

    // 2. Ensure embedding service is loaded before indexing starts.
    if let Err(e) = ensure_embedding_ready(container).await {
        return ApiResult::from_result::<AppError>(Err(e));
    }

    let document_scope = container.document_scope();
    if let Some(space_id) = requested_space_id.as_deref() {
        if let Err(e) = ensure_space_exists(document_scope.as_ref(), space_id).await {
            return ApiResult::from_result::<AppError>(Err(e));
        }
    }

    // 3. Execute use case with configured exclude patterns
    // Indexing without them would read files the user asked to leave out.
    let exclude_patterns = match container.settings_repository().get_all().await {
        Ok(settings) => settings.indexing.exclude_patterns,
        Err(e) => return ApiResult::from_result::<AppError>(Err(e)),
    };
    let use_case = container.index_directory_use_case();
    match use_case.execute(request, exclude_patterns).await {
        Ok(response) => {
            if let Some(space_id) = requested_space_id.as_deref() {
                if let Err(e) = assign_document_memberships(
                    document_scope.as_ref(),
                    &response.document_ids,
                    space_id,
                )
                .await
                {
                    tracing::error!(error = %e, space_id = %space_id, "Command: index_directory - SPACE_ASSIGNMENT_ERROR");
                    return ApiResult::from_result::<AppError>(Err(e));
                }
                if !response.document_ids.is_empty() {
                    container
                        .hub_spoke_trigger()
                        .on_documents_assigned_to_space(space_id, &response.document_ids)
                        .await;
                }
            }

            ApiResult::success(response)
        }
        Err(e) => ApiResult::from_result::<AppError>(Err(e)),
    }
}

/// Reindexes an existing document with fresh embeddings (DDD use case)
///
/// Removes old index data and re-indexes the document. Useful when file content
/// has changed or to refresh embeddings with updated models.
pub async fn reindex_document_impl(
    container: &Container,
    document_id: String,
) -> ApiResult<IndexFileResponseDto> {
    tracing::info!(document_id = %document_id, "Command: reindex_document - ENTRY");

    // 1. Ensure embedding service is loaded before reindexing starts.
    if let Err(e) = ensure_embedding_ready(container).await {
        return ApiResult::from_result::<AppError>(Err(e));
    }

    // 2. Execute use case
    let use_case = container.reindex_document_use_case();
    match use_case.execute(document_id.clone()).await {
        Ok(response) => {
            tracing::info!(
                document_id = %response.document_id,
                "Command: reindex_document - EXIT"
            );
            ApiResult::success(response)
        }
        Err(e) => {
            tracing::error!(document_id = %document_id, error = %e, "Command: reindex_document - ERROR");
            ApiResult::from_result::<AppError>(Err(e))
        }
    }
}

/// Core implementation - Deletes a document and all associated data (DDD use case)
pub async fn delete_document_impl(container: &Container, document_id: String) -> ApiResult<()> {
    let use_case = container.delete_document_use_case();
    ApiResult::from_result(delete_indexed_document(use_case.as_ref(), document_id).await)
}

/// The delete path shared by the `delete_document` command and the vault
/// note sink: ENTRY/EXIT logs and the ownership-aware use case.
pub(crate) async fn delete_indexed_document(
    pipeline: &dyn NoteRemovalPipeline,
    document_id: String,
) -> AppResult<()> {
    tracing::info!(document_id = %document_id, "Command: delete_document - ENTRY");

    // 1. Execute use case
    match pipeline.remove(document_id.clone()).await {
        Ok(()) => {
            tracing::info!(document_id = %document_id, "Command: delete_document - EXIT");
            Ok(())
        }
        Err(e) => {
            tracing::error!(document_id = %document_id, error = %e, "Command: delete_document - ERROR");
            Err(e)
        }
    }
}

/// Core implementation - Get indexing statistics
pub async fn get_indexing_stats_impl(container: &Container) -> ApiResult<IndexingStatsDto> {
    let repo = container.document_repository();

    // Query actual counts from database
    let indexed_documents = match repo.count_documents().await {
        Ok(count) => count,
        Err(e) => return ApiResult::from_result::<AppError>(Err(e)),
    };

    let total_chunks = match repo.count_chunks().await {
        Ok(count) => count,
        Err(e) => return ApiResult::from_result::<AppError>(Err(e)),
    };

    ApiResult::success(IndexingStatsDto {
        indexed_documents,
        total_chunks,
    })
}

/// Core implementation - Renames a document's display name
pub async fn rename_document_impl(
    container: &Container,
    document_id: String,
    new_name: String,
) -> ApiResult<crate::features::indexing::use_cases::rename_document::RenameDocumentResponseDto> {
    // 1. Execute use case (validation happens inside use case)
    let use_case = container.rename_document_use_case();
    ApiResult::from_result(
        use_case
            .execute(document_id.clone(), new_name.clone())
            .await,
    )
}

/// IndexProgress structure for progress reporting
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, Default)]
pub struct IndexProgress {
    pub is_indexing: bool,
    pub current_file: Option<String>,
    pub files_processed: u64,
    pub total_files: Option<u64>,
    pub percent_complete: Option<f32>,
    /// Number of files that failed in this run.
    pub failed: u64,
    /// "idle" | "scanning" | "processing" | "complete" | "error" | "cancelled".
    /// Serialised lowercase to match `IndexStatus` and the `indexing://progress`
    /// event payload, so the frontend has one vocabulary.
    pub status: String,
    /// True while a run is paused; drives Pause vs Resume in the UI.
    pub paused: bool,
    /// All failed files recorded for the active run, newest first, cleared on each new run.
    pub failures: Vec<crate::features::indexing::engine::state::IndexingFailure>,
}

/// Maximum failure entries serialized into each 2-second `get_index_progress`
/// IPC poll payload. `IndexingState` retains all failures for the active run in
/// memory (so dismissing one reveals earlier entries) and `IndexProgress.failed`
/// reports the exact total count, while this window keeps periodic polling O(1).
const MAX_PROGRESS_POLL_FAILURES: usize = 100;

/// Core implementation - Retrieves current indexing progress
///
/// Returns real-time progress from the indexing service.
pub async fn get_index_progress_impl(container: &Container) -> ApiResult<IndexProgress> {
    let state = container.indexing.indexing_state();
    let snapshot = state.get_snapshot();

    // Map infrastructure model to DTO
    ApiResult::success(IndexProgress {
        is_indexing: snapshot.is_active(),
        current_file: snapshot.current_file,
        files_processed: snapshot.processed as u64,
        total_files: Some(snapshot.total_files as u64),
        percent_complete: Some(snapshot.percentage),
        failed: snapshot.failed as u64,
        // `IndexStatus` serialises lowercase; round-tripping through
        // `serde_json::Value` gives exactly the word the event payload uses.
        status: serde_json::to_value(&snapshot.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "idle".to_string()),
        paused: state.is_paused(),
        failures: state.recent_failures(MAX_PROGRESS_POLL_FAILURES),
    })
}

/// Core implementation - Cancels an in-progress indexing operation
///
/// Signals the running indexing job to stop. The job will check for cancellation
/// flag periodically and stop processing new files.
pub async fn cancel_indexing_impl(container: &Container) -> ApiResult<()> {
    // Signal cancellation
    container.indexing.indexing_state().cancel();
    ApiResult::success(())
}

/// Sets the pause flag on `IndexingState`. The indexing loop checks the flag
/// between files, so an in-flight file finishes before the run stops.
pub async fn pause_indexing_impl(container: &Container) -> ApiResult<()> {
    container.indexing.indexing_state().pause();
    ApiResult::success(())
}

/// Mirror of `pause_indexing_impl`: clears the pause flag and wakes the run.
pub async fn resume_indexing_impl(container: &Container) -> ApiResult<()> {
    container.indexing.indexing_state().resume();
    ApiResult::success(())
}

/// Drop one entry from the run's failure list.
///
/// The list is the in-flight state of the current run, owned by
/// `IndexingState` and read by `get_index_progress`. Dismissing a failed file
/// in one view has to reach that state or the row reappears the moment another
/// view reads the snapshot. Unknown paths are a no-op, not an error — the entry
/// may already have been dismissed or cleared by a new run's `reset()`.
pub async fn clear_indexing_failure_impl(container: &Container, path: String) -> ApiResult<()> {
    container.indexing.indexing_state().clear_failure(&path);
    ApiResult::success(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_file_failure_preserves_error_codes_and_sanitizes_database_errors() {
        let db_err = IndexFileFailure::from_app_error(AppError::Database(
            "UNIQUE constraint failed: documents.checksum".to_string(),
        ))
        .into_api_result::<()>()
        .into_result()
        .unwrap_err();
        assert_eq!(db_err.code, ErrorCode::DatabaseError);
        assert_eq!(db_err.details.as_deref(), Some("UNIQUE constraint failed"));

        let busy_err = IndexFileFailure::from_app_error(AppError::DatabaseBusy(
            "database is locked".to_string(),
        ))
        .into_api_result::<()>()
        .into_result()
        .unwrap_err();
        assert_eq!(busy_err.code, ErrorCode::DatabaseBusy);

        let path_err =
            IndexFileFailure::path_validation("Path validation failed: outside root".to_string());
        assert!(path_err
            .error
            .to_string()
            .starts_with("Path validation failed: "));
        let api_path_err = path_err.into_api_result::<()>().into_result().unwrap_err();
        assert_eq!(api_path_err.code, ErrorCode::InvalidInput);
    }
}
