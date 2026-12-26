//! # Index File Use Case
//!
//! Indexes a single file into the document store.
//!
//! This use case orchestrates:
//! 1. File path validation
//! 2. File content reading
//! 3. Document aggregate creation with chunking
//! 4. Embedding generation for chunks
//! 5. Persistence to repository

use std::path::PathBuf;
use std::sync::Arc;

use crate::dto::{IndexFileRequestDto, IndexFileResponseDto};
use crate::LibraryGc;
use lattice_core::application::ports::{
    BlobLease, ContentAddressedStoragePort, ContentExtractionPort, DocumentIndexObserver,
    DocumentRepositoryPort, EmbeddingPort, EmbeddingRepositoryPort, FileStoragePort,
    SearchResultCachePort, VectorSearchPort,
};
use lattice_core::application::services::live_index::{
    publish_chunks_to_live_index, PublishedChunk,
};
use lattice_core::domain::entities::Document;
use lattice_core::domain::entities::Embedding;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::memory_admission::{MemoryProbe, SysinfoMemoryProbe};
use lattice_core::shared::persistence::Database;
use lattice_store::{document, embedding};
use tracing::instrument;

mod prepare;

// Type aliases for complex return types
/// Type alias for embedding with its vector representation.
pub type EmbeddingWithVector = (Embedding, Vec<f32>);

/// A document prepared for indexing: everything the commit needs, plus the
/// lease that keeps its library blob alive until that commit lands.
pub struct PreparedDocument {
    /// The aggregate, chunked and annotated, not yet marked indexed.
    pub document: Document,
    /// One dense vector per chunk, in chunk order.
    pub embeddings: Vec<EmbeddingWithVector>,
    /// Where the blob lives in the library.
    pub library_path: String,
    /// True when this import copied the blob into the library for the first
    /// time, which is what makes a failure from here on leave an orphan.
    pub imported_new: bool,
    /// The record written before the copy, cleared once the row commits or
    /// the blob is given back.
    pub import_intent: Option<i64>,
    /// A second name this import gave the blob, to keep clear of a private
    /// attachment; removed if the document never commits.
    pub created_alias: Option<PathBuf>,
    /// Held from the copy until the document row commits. Dropping it any
    /// earlier lets a concurrent delete or sweep remove the blob this
    /// document is about to point at.
    pub lease: BlobLease,
}

pub enum PrepareForIndexingOutcome {
    Prepared(Box<PreparedDocument>),
    Duplicate { document_id: String },
}

/// What [`IndexFileUseCase::import`] did with a file.
pub enum ImportOutcome {
    /// The file was already indexed; nothing was written.
    Duplicate { document_id: String },
    Imported {
        document_id: String,
        chunks_created: usize,
        /// Where the file lives in the library.
        file_path: String,
    },
}

/// Index file use case.
///
/// Coordinates indexing of a single file, including:
/// - File validation and content extraction
/// - Document chunking
/// - Embedding generation
/// - Persistence
///
/// ## Dependencies
///
/// - `ContentAddressedStoragePort`: Imports files to library storage
/// - `FileStoragePort`: Reads file content
/// - `EmbeddingPort`: Generates embeddings for chunks
/// - `RepositoryPort`: Persists document aggregate
/// - `EmbeddingRepositoryPort`: Persists chunk embeddings
pub struct IndexFileUseCase {
    content_storage: Arc<dyn ContentAddressedStoragePort>,
    file_storage: Arc<dyn FileStoragePort>,
    content_extractor: Arc<dyn ContentExtractionPort>,
    embedding_service: Arc<dyn EmbeddingPort>,
    document_repo: Arc<dyn DocumentRepositoryPort>,
    embedding_repo: Arc<dyn EmbeddingRepositoryPort>,
    database: Database,
    /// Shared in-memory vector index for runtime updates.
    /// When new embeddings are persisted, they are also added here
    /// so that newly indexed documents are immediately searchable.
    vector_search: Option<Arc<dyn VectorSearchPort>>,
    /// Search results cached against the corpus, dropped once a document
    /// lands so a repeated query sees it.
    query_cache: Option<Arc<dyn SearchResultCachePort>>,
    /// Told when a document is committed; the summary tier queues it.
    index_observer: Option<Arc<dyn DocumentIndexObserver>>,
    /// The library's collector, which records the blob an import is about to
    /// write, so a startup sweep may collect it if the import never commits.
    /// Without one, an import records nothing and gives no blob back.
    library_gc: Option<Arc<LibraryGc>>,
    /// Probes available system memory before extracting and chunking a file.
    memory_probe: Arc<dyn MemoryProbe>,
}

impl IndexFileUseCase {
    /// Create a new index file use case.
    pub fn new(
        content_storage: Arc<dyn ContentAddressedStoragePort>,
        file_storage: Arc<dyn FileStoragePort>,
        content_extractor: Arc<dyn ContentExtractionPort>,
        embedding_service: Arc<dyn EmbeddingPort>,
        document_repo: Arc<dyn DocumentRepositoryPort>,
        embedding_repo: Arc<dyn EmbeddingRepositoryPort>,
        database: Database,
    ) -> Self {
        Self {
            content_storage,
            file_storage,
            content_extractor,
            embedding_service,
            document_repo,
            embedding_repo,
            database,
            vector_search: None,
            query_cache: None,
            index_observer: None,
            library_gc: None,
            memory_probe: Arc::new(SysinfoMemoryProbe),
        }
    }

    /// Override the memory probe (primarily for deterministic testing).
    #[must_use]
    pub fn with_memory_probe(mut self, memory_probe: Arc<dyn MemoryProbe>) -> Self {
        self.memory_probe = memory_probe;
        self
    }

    /// Record, and give back, the blobs imports write through `gc`, the
    /// collector of the same library.
    #[must_use]
    pub fn with_library_gc(mut self, gc: Arc<LibraryGc>) -> Self {
        self.library_gc = Some(gc);
        self
    }

    /// The collector of this use case's library; without one configured, one
    /// that keeps no records and whose gate is shut.
    fn library_gc(&self) -> Arc<LibraryGc> {
        match &self.library_gc {
            Some(gc) => Arc::clone(gc),
            None => Arc::new(LibraryGc::new(
                Arc::clone(&self.content_storage),
                Arc::clone(&self.document_repo),
                Arc::default(),
            )),
        }
    }

    /// Set the shared in-memory vector index for runtime updates.
    ///
    /// When set, newly indexed embeddings are also added to this index
    /// so they become immediately searchable without requiring an app restart.
    pub fn with_vector_search(mut self, vs: Arc<dyn VectorSearchPort>) -> Self {
        self.vector_search = Some(vs);
        self
    }

    /// Invalidate `cache` whenever a document becomes searchable.
    #[must_use]
    pub fn with_query_cache(mut self, cache: Arc<dyn SearchResultCachePort>) -> Self {
        self.query_cache = Some(cache);
        self
    }

    /// Tell `observer` about every document this use case commits.
    #[must_use]
    pub fn with_index_observer(mut self, observer: Arc<dyn DocumentIndexObserver>) -> Self {
        self.index_observer = Some(observer);
        self
    }

    fn invalidate_query_cache(&self) {
        if let Some(cache) = &self.query_cache {
            cache.invalidate_corpus();
        }
    }

    /// Execute file indexing.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - File path is invalid or inaccessible
    /// - File content cannot be read
    /// - Chunking fails
    /// - Embedding generation fails
    /// - Persistence fails
    #[instrument(skip(self, request), fields(file_path = %request.path))]
    pub async fn execute(&self, request: IndexFileRequestDto) -> Result<IndexFileResponseDto> {
        match self.import(request, None, &|| false).await? {
            ImportOutcome::Duplicate { document_id } => {
                let document = self
                    .document_repo
                    .find_by_id(&document_id)
                    .await?
                    .ok_or_else(|| {
                        AppError::NotFound(format!("Saved document {document_id} not found"))
                    })?;
                Ok(IndexFileResponseDto {
                    document_id,
                    chunks_created: document.chunks().len(),
                    status: "already_indexed".into(),
                    error: None,
                    file_path: document.file_path().display().to_string(),
                })
            }
            ImportOutcome::Imported {
                document_id,
                chunks_created,
                file_path,
            } => Ok(IndexFileResponseDto {
                document_id,
                chunks_created,
                file_path,
                status: "imported".into(),
                error: None,
            }),
        }
    }

    /// Import one file: into the library, or, with `attach_to`, as a private
    /// attachment of that conversation.
    ///
    /// Preparation is slow and holds no lock, so the library and a chat can
    /// both be preparing the same file. The commit refuses to merge the two,
    /// and the one that lost prepares again: it now sees the other's document
    /// and takes the same route as if the imports had come one after the other.
    ///
    /// `stopped` is asked between preparation and commit, the last moment an
    /// import can be given up without leaving anything behind.
    ///
    /// # Errors
    ///
    /// `AppError::Cancelled` if `stopped` said so, otherwise as [`Self::execute`].
    pub async fn import(
        &self,
        request: IndexFileRequestDto,
        attach_to: Option<&str>,
        stopped: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<ImportOutcome> {
        let mut lost_the_path = false;
        loop {
            let prepared = match attach_to {
                Some(_) => self.prepare_for_attachment(request.clone()).await?,
                None => self.prepare_for_indexing(request.clone()).await?,
            };
            let prepared = match prepared {
                PrepareForIndexingOutcome::Duplicate { document_id } => {
                    return Ok(ImportOutcome::Duplicate { document_id });
                }
                PrepareForIndexingOutcome::Prepared(prepared) => *prepared,
            };
            if stopped() {
                self.discard_prepared(prepared).await;
                return Err(AppError::Cancelled("The import was stopped".into()));
            }
            let chunks_created = prepared.document.chunks().len();
            let file_path = prepared.library_path.clone();
            if let Some(document_id) = self.commit_prepared(prepared, attach_to).await? {
                return Ok(ImportOutcome::Imported {
                    document_id,
                    chunks_created,
                    file_path,
                });
            }
            // The second preparation saw the committed document, so losing
            // again means its row does not match its file; do not spin on it.
            if lost_the_path {
                return Err(AppError::Conflict(format!(
                    "Another import is filing {}; try again",
                    request.path
                )));
            }
            lost_the_path = true;
        }
    }

    /// Hand back the blob an import copied but never referenced.
    ///
    /// Best effort by design: the import has already failed, and a blob left
    /// behind is collected by the next startup sweep through its record. Runs
    /// the same [`LibraryGc`] path as deletion, so a blob another document
    /// shares is still refused.
    async fn release_failed_import(&self, hash: &str, intent: Option<i64>) {
        self.library_gc().import_failed(hash, intent).await;
    }

    /// Record that this import is about to write `hash`'s bytes.
    async fn begin_import(&self, hash: &str) -> Result<Option<i64>> {
        self.library_gc().begin_import(hash).await
    }

    /// The import that recorded `intent` no longer needs the record.
    async fn end_import(&self, intent: Option<i64>) {
        self.library_gc().end_import(intent).await;
    }

    /// Abandon a prepared document that will never be committed.
    ///
    /// Nothing will ever reference the files this import wrote. Hand the blob
    /// back through the same [`LibraryGc`] path deletion uses, rather than
    /// leaving an orphan for the next startup sweep.
    async fn discard_prepared(&self, prepared: PreparedDocument) {
        let PreparedDocument {
            imported_new,
            import_intent,
            created_alias,
            lease,
            ..
        } = prepared;
        remove_unused_alias(created_alias).await;
        let library_hash = lease.hash().to_string();
        // Release the lease first, or the collector would refuse its own
        // caller's blob as still being imported.
        drop(lease);
        if imported_new {
            self.release_failed_import(&library_hash, import_intent)
                .await;
        }
    }

    /// Commit a prepared document atomically, then publish it to runtime search.
    /// Preparation never holds a database transaction or another file's data.
    ///
    /// Returns `None`, with nothing written, when the file's path went to a
    /// document of the other scope since preparation (see [`save_document`]).
    async fn commit_prepared(
        &self,
        mut prepared: PreparedDocument,
        attach_to: Option<&str>,
    ) -> Result<Option<String>> {
        // Status and the complete chunk/vector set commit in the same transaction.
        prepared.document.mark_indexed();
        let saved = save_document(
            &self.database,
            &prepared.document,
            &prepared.embeddings,
            attach_to,
        )
        .await;
        let (document_id, stale_chunk_ids) = match saved {
            Ok(Some(saved)) => saved,
            Ok(None) => {
                self.discard_prepared(prepared).await;
                return Ok(None);
            }
            Err(error) => {
                self.discard_prepared(prepared).await;
                return Err(error);
            }
        };
        let PreparedDocument {
            document,
            embeddings,
            import_intent,
            lease,
            ..
        } = prepared;
        // The row is durable, so the document itself now protects the blob and
        // this import's lease and record have done their job.
        drop(lease);
        self.end_import(import_intent).await;
        if let Some(search) = self.vector_search.clone() {
            let stale_keys: Vec<_> = stale_chunk_ids
                .iter()
                .map(|id| lattice_core::shared::persistence::embedding_encoding::vector_key(id))
                .collect();
            tokio::task::spawn_blocking(move || search.remove_embeddings(&stale_keys))
                .await
                .map_err(|e| AppError::Other(format!("Search cleanup task failed: {e}")))??;
        }
        self.publish_document(&document_id, &document, embeddings)
            .await?;
        self.invalidate_query_cache();
        // Summaries are a background tier: this returns before the model is
        // even consulted, and does nothing at all while the tier is off.
        if let Some(observer) = &self.index_observer {
            observer.document_indexed(&document_id).await;
        }
        Ok(Some(document_id))
    }

    async fn publish_stored_document(&self, document_id: &str) -> Result<()> {
        if self.vector_search.is_none() {
            return Ok(());
        }
        let document = self
            .document_repo
            .find_by_id(document_id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Saved document {document_id} not found")))?;
        let embeddings = self.embedding_repo.find_by_document_id(document_id).await?;
        self.publish_document(document_id, &document, embeddings)
            .await?;
        self.invalidate_query_cache();
        Ok(())
    }

    async fn publish_document(
        &self,
        document_id: &str,
        document: &Document,
        embeddings: Vec<EmbeddingWithVector>,
    ) -> Result<()> {
        let Some(search) = self.vector_search.clone() else {
            return Ok(());
        };
        // Match by ID: repository ordering need not match chunk order.
        let mut vectors: std::collections::HashMap<_, _> = embeddings
            .into_iter()
            .map(|(embedding, vector)| (embedding.chunk_id().to_string(), vector))
            .collect();
        let chunks: Result<Vec<_>> = document
            .chunks()
            .iter()
            .map(|chunk| {
                let embedding = vectors.remove(chunk.id().as_str()).ok_or_else(|| {
                    AppError::InvalidState(format!(
                        "Saved document is missing an embedding for chunk {}",
                        chunk.id()
                    ))
                })?;
                Ok(PublishedChunk {
                    chunk_id: chunk.id().to_string(),
                    content: chunk.content().to_owned(),
                    embedding,
                })
            })
            .collect();
        publish_chunks_to_live_index(search, self.query_cache.as_deref(), document_id, chunks?)
            .await
    }
}

/// Writes the document with its chunks and vectors in one unit of work, and
/// returns the persisted document id along with the chunk ids whose vectors
/// the new set replaces.
///
/// A path belongs to one document, and a library document and a chat's private
/// attachment must never become the same one. Preparation chose this path
/// without a lock, so the choice is checked here, where no other write can come
/// between: if a document of the other scope holds the path, nothing is written
/// and the result is `None`. The owner lands with the row, so an attachment is
/// never visible to the library, not even for a moment.
async fn save_document(
    database: &Database,
    document: &Document,
    embeddings: &[EmbeddingWithVector],
    attach_to: Option<&str>,
) -> Result<Option<(String, Vec<String>)>> {
    let mut tx = database.begin_write().await?;
    let file_path = document.file_path().display().to_string();
    let holder = document::ops::find_holder_of_path(&mut tx, &file_path).await?;
    // An attachment that re-reads a document already filed in the library
    // leaves it filed.
    let mut stays_filed = false;
    if let Some((holder_id, owner)) = &holder {
        match (attach_to, owner) {
            (None, Some(_)) => return Ok(None),
            (Some(_), None) if holder_id != document.id().as_str() => return Ok(None),
            (Some(_), None) => stays_filed = true,
            (None, None) | (Some(_), Some(_)) => {}
        }
    }
    let lookup_id = holder
        .as_ref()
        .map_or_else(|| document.id().as_str(), |(id, _)| id.as_str());
    let stale_chunk_ids = embedding::ops::find_by_document_id(&mut tx, lookup_id)
        .await?
        .into_iter()
        .map(|(embedding, _)| embedding.chunk_id().to_string())
        .collect();
    let persisted_id = document::ops::save_aggregate(&mut tx, document).await?;
    embedding::ops::save_batch(&mut tx, embeddings.to_vec()).await?;
    if let Some(conversation_id) = attach_to.filter(|_| !stays_filed) {
        document::ops::attach_to_conversation(&mut tx, &persisted_id, conversation_id).await?;
    }
    tx.commit().await?;
    Ok(Some((persisted_id, stale_chunk_ids)))
}

/// Removes a second name nothing refers to. Best effort: a name left behind
/// goes with the blob's folder when the blob is collected.
async fn remove_unused_alias(alias: Option<PathBuf>) {
    let Some(alias) = alias else { return };
    if let Err(error) = tokio::fs::remove_file(&alias).await {
        tracing::warn!(path = %alias.display(), %error, "Could not remove an unused library file name");
    }
}
