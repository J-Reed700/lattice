//! Cross-boundary indexing ports and shared chunking policies.
//!
//! Defined here so the indexing engine, watched folders, and desktop command /
//! vault adapters share one contract without depending on `lattice-desktop`.

use async_trait::async_trait;

use crate::dto::{IndexFileRequestDto, IndexFileResponseDto};
use crate::use_cases::{DeleteDocumentUseCase, IndexFileUseCase};
use lattice_core::shared::error::Result;

/// Chunk size used when the user's indexing settings cannot be read.
pub const DEFAULT_CHUNK_TOKENS: usize = 800;

/// The chunk-size policy every index path applies to the user's setting: the
/// setting as given, never below one.
#[must_use]
pub fn chunk_tokens_for(chunk_size: u32) -> usize {
    (chunk_size as usize).max(1)
}

/// The embedding model must be loaded and ready before a file is indexed.
///
/// Deliberately a one-method port rather than a `Container` or an
/// `EmbeddingPort`: the index path only needs the readiness gate.
#[async_trait]
pub trait EmbeddingReadiness: Send + Sync {
    /// Load the active model if needed and verify it is ready.
    async fn ensure_ready(&self) -> Result<()>;
}

/// The half of the indexing pipeline the single-file path drives: one file
/// in, document row and vectors out. Implemented by [`IndexFileUseCase`] so
/// every path runs the exact pipeline a user-initiated index runs.
#[async_trait]
pub trait FileIndexPipeline: Send + Sync {
    /// Run the full index pipeline for one file.
    async fn submit(&self, request: IndexFileRequestDto) -> Result<IndexFileResponseDto>;
}

#[async_trait]
impl FileIndexPipeline for IndexFileUseCase {
    async fn submit(&self, request: IndexFileRequestDto) -> Result<IndexFileResponseDto> {
        self.execute(request).await
    }
}

/// The ownership-aware half: drops a document row and its vectors, and
/// the file on disk only when Lattice owns it. Implemented by
/// [`DeleteDocumentUseCase`].
#[async_trait]
pub trait NoteRemovalPipeline: Send + Sync {
    /// Delete the document with this id.
    async fn remove(&self, document_id: String) -> Result<()>;
}

#[async_trait]
impl NoteRemovalPipeline for DeleteDocumentUseCase {
    async fn remove(&self, document_id: String) -> Result<()> {
        self.execute(document_id).await.map(|_| ())
    }
}
