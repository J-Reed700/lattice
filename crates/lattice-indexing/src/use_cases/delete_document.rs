//! # Delete Document Use Case
//!
//! Deletes a document and everything that belongs to it: rows, vectors, and —
//! only when Lattice owns it — the file on disk.
//!
//! ## Ownership rule
//!
//! `documents.file_path` can point at three quite different things, and only
//! two of them are ours to delete:
//!
//! - a blob in the content-addressed library: released by hash through
//!   [`LibraryGc`], which refuses while another document shares the content or
//!   an import is mid-flight on it;
//! - a web archive article: deleted through the archive service;
//! - anything else — a vault note, a file indexed where the user keeps it —
//!   is logged and left alone.

use std::path::Path;
use std::sync::Arc;

use crate::LibraryGc;
use lattice_core::application::ports::{
    ContentAddressedStoragePort, DocumentIndexObserver, SearchResultCachePort, VectorSearchPort,
};
use lattice_core::domain::entities::Chunk;
use lattice_core::domain::ports::article_archive::ArticleArchive;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_store::{chunk, document};
use serde::{Deserialize, Serialize};

/// Request to delete a document.
///
/// Contains the document ID to be deleted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteDocumentRequestDto {
    /// ID of the document to delete
    pub document_id: String,
}

/// Response from deleting a document.
///
/// Contains the deletion status and confirmation message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteDocumentResponseDto {
    /// Deletion status (e.g., "deleted", "not_found")
    pub status: String,

    /// Confirmation or error message
    pub message: String,
}

/// Delete document use case.
///
/// Coordinates deletion of a document and all its associated data, including:
/// - Text chunks and every child row that cascades from the document
/// - Vector embeddings from the search index
/// - The file on disk, when Lattice owns it
///
/// ## Business Rules
///
/// - Document must exist to be deleted
/// - Chunks and the document row go in one transaction; foreign keys cascade
///   embeddings, images, tags, favorites, memberships and web assets
/// - Vector keys and the artifact on disk are removed only after that commit
/// - A file Lattice does not own is never deleted
pub struct DeleteDocumentUseCase {
    vector_search: Arc<dyn VectorSearchPort>,
    database: Database,
    library: Arc<dyn ContentAddressedStoragePort>,
    library_gc: Arc<LibraryGc>,
    web_archive: Arc<dyn ArticleArchive>,
    /// Search results cached against the corpus, dropped once a document
    /// goes so a repeated query stops finding it.
    query_cache: Option<Arc<dyn SearchResultCachePort>>,
    /// Told before a document's rows go; the summary tier drops its vectors.
    index_observer: Option<Arc<dyn DocumentIndexObserver>>,
}

impl DeleteDocumentUseCase {
    /// Create a new delete document use case.
    pub fn new(
        vector_search: Arc<dyn VectorSearchPort>,
        database: Database,
        library: Arc<dyn ContentAddressedStoragePort>,
        library_gc: Arc<LibraryGc>,
        web_archive: Arc<dyn ArticleArchive>,
    ) -> Self {
        Self {
            vector_search,
            database,
            library,
            library_gc,
            web_archive,
            query_cache: None,
            index_observer: None,
        }
    }

    /// Invalidate `cache` whenever a document is deleted.
    #[must_use]
    pub fn with_query_cache(mut self, cache: Arc<dyn SearchResultCachePort>) -> Self {
        self.query_cache = Some(cache);
        self
    }

    /// Tell `observer` about every document this use case deletes.
    #[must_use]
    pub fn with_index_observer(mut self, observer: Arc<dyn DocumentIndexObserver>) -> Self {
        self.index_observer = Some(observer);
        self
    }

    /// Test-only accessor for the garbage collector bound to this use case.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn library_gc(&self) -> &Arc<LibraryGc> {
        &self.library_gc
    }

    /// Execute document deletion.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Document not found (AppError::NotFound)
    /// - Chunk retrieval fails (AppError::Database)
    /// - Vector embedding removal fails (AppError::SearchFailed)
    /// - Chunk deletion fails (AppError::Database)
    /// - Document deletion fails (AppError::Database)
    pub async fn execute(&self, document_id: String) -> Result<DeleteDocumentResponseDto> {
        // 1. Fail fast on a missing document before anyone is told about it;
        //    the write below checks again.
        let mut read = self.database.begin_read().await?;
        document::ops::find_file_path_by_id(&mut read, &document_id).await?;
        read.commit().await?;

        // Drop summary vectors before the rows go so the summary index never
        // keeps a dead entry (rows themselves cascade on delete).
        if let Some(observer) = &self.index_observer {
            observer.document_deleted(&document_id).await;
        }

        // 2. What the artifact is, the chunks and the document row in one
        //    transaction. Both lookups are metadata-only: a document that
        //    failed before it was ever chunked must still be deletable.
        let mut tx = self.database.begin_write().await?;
        let DeletedRows {
            file_path,
            checksum,
            chunks,
        } = delete_rows(&mut tx, self.library.as_ref(), &document_id).await?;
        tx.commit().await?;

        // The rows are durably deleted in SQLite. Invalidate cached search
        // results and dispose of any Lattice-owned artifact immediately after
        // commit so a vector-index removal error cannot leave deleted documents
        // cached until TTL or strand owned files on disk.
        if let Some(cache) = &self.query_cache {
            cache.invalidate_corpus();
        }
        self.dispose_artifact(&document_id, &file_path, &checksum)
            .await;

        let chunks_count = chunks.len();

        // 3. Remove vector embeddings AFTER DB commit.
        // If this fails, surface error to user (DB state is already committed).
        // Key comes from the one canonical scheme (`encoding::vector_key`),
        // shared with the writers and the startup rebuild.
        let embedding_keys: Vec<String> = chunks
            .iter()
            .map(|chunk| {
                lattice_core::shared::persistence::embedding_encoding::vector_key(
                    &chunk.id().to_string(),
                )
            })
            .collect();
        let vector_search = Arc::clone(&self.vector_search);
        tokio::task::spawn_blocking(move || vector_search.remove_embeddings(&embedding_keys))
            .await
            .map_err(|e| AppError::Other(format!("Vector deletion task failed: {}", e)))??;

        // Re-invalidate after vector removal in case a concurrent search raced
        // between SQLite commit and USearch cleanup.
        if let Some(cache) = &self.query_cache {
            cache.invalidate_corpus();
        }

        Ok(DeleteDocumentResponseDto {
            status: "deleted".to_string(),
            message: format!(
                "Document {} and {} associated chunks deleted successfully",
                document_id, chunks_count
            ),
        })
    }

    /// Delete the file this document described, if Lattice owns it.
    ///
    /// Deliberately infallible: the rows are already gone, and a file that
    /// could not be removed is an orphan the startup sweep collects, not a
    /// reason to tell the user the delete failed.
    async fn dispose_artifact(&self, document_id: &str, file_path: &str, checksum: &str) {
        let path = Path::new(file_path);

        if self.library.owns(path) {
            // By hash, never by path: another document may share this content.
            match self.library_gc.release(checksum).await {
                Ok(removal) => tracing::info!(
                    %document_id,
                    %checksum,
                    ?removal,
                    "Released the library blob behind a deleted document"
                ),
                Err(error) => tracing::warn!(
                    %document_id,
                    %checksum,
                    %error,
                    "Could not release the library blob; the next startup sweep will retry"
                ),
            }
            return;
        }

        if self.web_archive.owns(path) {
            match self.web_archive.delete_article(path).await {
                Ok(()) => tracing::info!(
                    %document_id,
                    file_path,
                    "Deleted the archived article behind a deleted document"
                ),
                Err(error) => tracing::warn!(
                    %document_id,
                    file_path,
                    %error,
                    "Could not delete the archived article (non-fatal)"
                ),
            }
            return;
        }

        tracing::info!(
            %document_id,
            file_path,
            "Document removed; its file is not ours and was left in place"
        );
    }
}

/// What the delete transaction read before the rows went.
struct DeletedRows {
    file_path: String,
    checksum: String,
    chunks: Vec<Chunk>,
}

async fn delete_rows(
    tx: &mut WriteTx,
    library: &dyn ContentAddressedStoragePort,
    document_id: &str,
) -> Result<DeletedRows> {
    if !document::ops::exists(tx, document_id).await? {
        return Err(AppError::NotFound(format!(
            "Document not found: {}",
            document_id
        )));
    }
    let file_path = document::ops::find_file_path_by_id(tx, document_id).await?;
    let checksum = document::ops::find_checksum_by_id(tx, document_id).await?;
    let releases_blob = library.owns(Path::new(&file_path));
    let chunks = chunk::ops::find_by_document(tx, document_id).await?;
    chunk::ops::delete_by_document(tx, document_id).await?;
    if releases_blob {
        document::ops::delete_and_release_blob(tx, document_id).await?;
    } else {
        document::ops::delete(tx, document_id).await?;
    }
    Ok(DeletedRows {
        file_path,
        checksum,
        chunks,
    })
}
