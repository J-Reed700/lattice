//! Tauri commands for tracking and listing recently accessed documents.
//!
//! Retains full access history without count eviction; queries bound volume via `limit`.

use crate::interfaces::di::Container;
use lattice_core::application::contracts::recent_documents::RecentDocument;
use lattice_core::application::ports::RecentDocumentsRepositoryPort;
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RecentDocumentOperation {
    Track {
        document_id: String,
    },
    GetRecent {
        limit: usize,
    },
    Clear {
        #[serde(default)]
        before_date: Option<String>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "camelCase")]
pub enum RecentDocumentResponse {
    Tracked,
    Documents(Vec<RecentDocument>),
    Cleared { cleared_count: usize },
}

/// Unified dispatcher for recent document operations (track/getRecent/clear)
///
/// Single command that handles all recent document operations via enum dispatch pattern.
/// Useful for TypeScript callers that want to batch operations or use type-safe dispatching.
///
/// # Operation Types
///
/// - **Track**: Record document access (updates timestamp, increments count)
/// - **GetRecent**: Retrieve recent documents list (at most `limit`, which must be at least 1)
/// - **Clear**: Delete all recent document history
///
/// # Architecture
///
/// Enum dispatch pattern delegating to internal implementations
pub async fn recent_document_operation(
    operation: RecentDocumentOperation,
    container: State<'_, Container>,
) -> Result<RecentDocumentResponse, AppError> {
    let repository = container.recent_documents_repository();
    match operation {
        RecentDocumentOperation::Track { document_id } => {
            track_document_access_internal(&document_id, repository.as_ref()).await?;
            Ok(RecentDocumentResponse::Tracked)
        }
        RecentDocumentOperation::GetRecent { limit } => {
            let docs = get_recent_documents_internal(limit, repository.as_ref()).await?;
            Ok(RecentDocumentResponse::Documents(docs))
        }
        RecentDocumentOperation::Clear { before_date } => {
            let cleared_count =
                clear_recent_documents_internal(before_date.as_deref(), repository.as_ref())
                    .await?;
            Ok(RecentDocumentResponse::Cleared { cleared_count })
        }
    }
}

/// Track document access with timestamp and count update
///
/// Records document access by updating timestamp and incrementing access count. If document
/// is already tracked, updates existing record. If not tracked, creates new record.
///
/// # Behavior
///
/// 1. **Validation**: Check document exists in documents table
/// 2. **Upsert**:
///    - If exists: UPDATE last_accessed_at, increment access_count
///    - If not exists: INSERT new record with access_count = 1
///
/// # Idempotency
///
/// Safe to call multiple times for same document - each call increments access_count
/// and updates timestamp. No duplicate records created.
///
/// # Architecture
///
/// Thin controller delegating to `track_document_access_internal`
pub async fn track_document_access(
    document_id: String,
    container: State<'_, Container>,
) -> Result<(), AppError> {
    let repository = container.recent_documents_repository();
    track_document_access_internal(&document_id, repository.as_ref())
        .await
        .map_err(|e| AppError::Other(format!("Failed to track document access: {}", e)))
}

async fn track_document_access_internal(
    document_id: &str,
    repository: &dyn RecentDocumentsRepositoryPort,
) -> Result<()> {
    repository.track_access(document_id).await
}

async fn get_recent_documents_internal(
    limit: usize,
    repository: &dyn RecentDocumentsRepositoryPort,
) -> Result<Vec<RecentDocument>> {
    Ok(repository
        .get_recent_documents(limit)
        .await?
        .into_iter()
        .map(RecentDocument::from)
        .collect())
}

/// Clear all recent document history
///
/// Deletes all records from recent_documents table. Use for privacy, cleanup, or reset scenarios.
/// This operation is permanent and cannot be undone. Actual documents in documents table remain
/// unaffected - only the recent access tracking history is cleared.
///
/// # Query
///
/// ```sql
/// DELETE FROM recent_documents
/// ```
///
/// # Warning
///
/// This operation is **permanent** and **irreversible**. Recent document history cannot be
/// recovered after clearing. Use with caution in production environments.
///
/// # Architecture
///
/// Thin controller delegating to `clear_recent_documents_internal`
pub async fn clear_recent_documents(
    before_date: Option<String>,
    container: State<'_, Container>,
) -> Result<usize, AppError> {
    let repository = container.recent_documents_repository();
    clear_recent_documents_internal(before_date.as_deref(), repository.as_ref())
        .await
        .map_err(|e| AppError::Other(format!("Failed to clear recent documents: {}", e)))
}

async fn clear_recent_documents_internal(
    before_date: Option<&str>,
    repository: &dyn RecentDocumentsRepositoryPort,
) -> Result<usize> {
    repository.clear_recent_history(before_date).await
}

// `list_all_documents` lives in document_list.rs, which returns the full
// DocumentMetadataDto.

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use lattice_core::application::contracts::recent_documents::RecentDocumentRecord;
    use std::sync::Mutex;

    struct RecordingRecentRepo {
        last_before_date: Mutex<Option<Option<String>>>,
    }

    #[async_trait]
    impl RecentDocumentsRepositoryPort for RecordingRecentRepo {
        async fn track_access(&self, _document_id: &str) -> Result<()> {
            Ok(())
        }
        async fn get_recent_documents(&self, _limit: usize) -> Result<Vec<RecentDocumentRecord>> {
            Ok(Vec::new())
        }
        async fn clear_recent_history(&self, before_date: Option<&str>) -> Result<usize> {
            *self.last_before_date.lock().unwrap() = Some(before_date.map(str::to_owned));
            Ok(3)
        }
    }

    #[tokio::test]
    async fn clear_recent_documents_internal_forwards_before_date() {
        let repo = RecordingRecentRepo {
            last_before_date: Mutex::new(None),
        };
        let cleared = clear_recent_documents_internal(Some("2026-01-01T00:00:00Z"), &repo)
            .await
            .unwrap();
        assert_eq!(cleared, 3);
        assert_eq!(
            *repo.last_before_date.lock().unwrap(),
            Some(Some("2026-01-01T00:00:00Z".to_string()))
        );
    }
}
