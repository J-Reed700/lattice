//! The library's side of [`LibraryPassagesPort`]: a document's chunks as the
//! library stored them, and [`HybridSearchUseCase`] confined to a caller's
//! documents.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;

use super::HybridSearchUseCase;
use lattice_core::application::contracts::search::SearchRequestDto;
use lattice_core::application::ports::{
    ChunkRepositoryPort, DocumentRepository, LibraryChunk, LibraryDocumentText, LibraryPassageHit,
    LibraryPassagesPort,
};
use lattice_core::domain::DocumentStatus;
use lattice_core::shared::error::{AppError, Result};

pub struct LibraryPassages {
    search: Arc<HybridSearchUseCase>,
    documents: Arc<dyn DocumentRepository>,
    chunks: Arc<dyn ChunkRepositoryPort>,
}

impl LibraryPassages {
    pub fn new(
        search: Arc<HybridSearchUseCase>,
        documents: Arc<dyn DocumentRepository>,
        chunks: Arc<dyn ChunkRepositoryPort>,
    ) -> Self {
        Self {
            search,
            documents,
            chunks,
        }
    }
}

#[async_trait]
impl LibraryPassagesPort for LibraryPassages {
    fn model_identity(&self) -> String {
        self.search.model_identity()
    }

    async fn document_text(&self, document_id: &str) -> Result<Option<LibraryDocumentText>> {
        let Some(document) = self.documents.find_by_id(document_id).await? else {
            return Ok(None);
        };
        if document.status() != DocumentStatus::Indexed {
            return Err(AppError::InvalidInput(
                "The document is not fully indexed. Let its import finish before adding it as a reference.".into(),
            ));
        }
        // One read returns one consistent set of chunks, so a re-import
        // racing this call yields the old document or the new, never a mix.
        let chunks = self.chunks.find_by_document(document_id).await?;
        if chunks.is_empty() {
            return Ok(None);
        }
        Ok(Some(LibraryDocumentText {
            title: document.file_name().to_owned(),
            file_path: document.file_path().to_string_lossy().into_owned(),
            mime_type: document.mime_type().to_owned(),
            chunks: chunks
                .iter()
                .map(|chunk| LibraryChunk {
                    id: chunk.id().as_str().to_owned(),
                    text: chunk.content().to_owned(),
                })
                .collect(),
        }))
    }

    async fn search(
        &self,
        query: &str,
        document_ids: &HashSet<String>,
        limit: usize,
    ) -> Result<Vec<LibraryPassageHit>> {
        if document_ids.is_empty() || query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let response = self
            .search
            .execute_scoped(
                SearchRequestDto::hybrid(query, limit),
                None,
                Some(document_ids),
            )
            .await?;
        Ok(response
            .results
            .into_iter()
            .filter_map(|result| {
                Some(LibraryPassageHit {
                    document_id: result.document_id?,
                    chunk_id: result.id,
                    score: result.score,
                })
            })
            .collect())
    }
}
