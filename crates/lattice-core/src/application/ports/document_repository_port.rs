//! Document repository port for document-specific queries.
//!
//! This port extends the generic RepositoryPort with document-specific operations.
//! While the generic repository handles basic CRUD, this port provides document
//! domain operations like path lookups and file existence checks.

use crate::application::ports::repository_port::RepositoryPort;
use crate::domain::entities::Document;
use crate::shared::error::Result;
use crate::shared::persistence::Page;
use async_trait::async_trait;

/// Port for document-specific repository operations.
///
/// Extends the generic RepositoryPort with document-specific operations.
/// Provides operations for working with document-file relationships
/// and document metadata lookups.
#[async_trait]
pub trait DocumentRepositoryPort: RepositoryPort<Document> {
    /// List document metadata without requiring indexed chunks or loading document bodies.
    /// Pending and failed documents remain visible in the inventory.
    async fn list_metadata(&self) -> Result<Vec<Document>> {
        self.find_all().await
    }

    /// Metadata for just these documents, in no particular order; unknown ids
    /// are left out. For callers holding a handful of search hits, which
    /// should not read the whole library to label them.
    async fn find_metadata_by_ids(&self, ids: &[String]) -> Result<Vec<Document>> {
        let wanted: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        Ok(self
            .list_metadata()
            .await?
            .into_iter()
            .filter(|doc| wanted.contains(doc.id().as_str()))
            .collect())
    }

    /// Find the file path for a document by its ID.
    ///
    /// # Errors
    ///
    /// - `AppError::NotFound` if document does not exist
    /// - `AppError::Database` if query fails
    /// - `AppError::InvalidInput` if document ID is invalid
    async fn find_file_path_by_id(&self, document_id: &str) -> Result<String>;

    /// Check if a document exists by ID.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn document_exists(&self, document_id: &str) -> Result<bool>;

    /// Find document ID by file path.
    ///
    /// Reverse lookup from file path to document ID.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn find_id_by_path(&self, file_path: &str) -> Result<Option<String>>;

    /// Delete a document by ID.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if delete operation fails
    async fn delete(&self, document_id: &str) -> Result<()>;

    /// Delete a document whose file is a library blob, recording in the same
    /// write that the blob was let go of, so a release this process does not
    /// finish is finished at the next start. Required, so no repository can
    /// skip the record by accident.
    async fn delete_and_release_blob(&self, document_id: &str) -> Result<()>;

    /// Find a document by its content checksum.
    ///
    /// This is used for duplicate detection during indexing to avoid re-indexing
    /// files that have already been processed.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn find_by_checksum(
        &self,
        checksum: &crate::domain::value_objects::Checksum,
    ) -> Result<Option<Document>>;

    /// Count total number of indexed documents.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn count_documents(&self) -> Result<i64>;

    /// Count total number of chunks across all documents.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn count_chunks(&self) -> Result<i64>;

    /// How many documents reference this content checksum.
    ///
    /// The library stores one blob per checksum, so this is the question the
    /// blob garbage collector asks before removing anything: a checksum with
    /// no documents behind it is an orphan.
    ///
    /// The default derives the answer from [`Self::find_by_checksum`], which
    /// is enough for the only use (is it referenced at all?). Persistent
    /// repositories override it with a `COUNT(*)`.
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidInput` if `checksum` is not a valid checksum
    /// - `AppError::Database` if query fails
    async fn count_by_checksum(&self, checksum: &str) -> Result<u64> {
        let checksum = crate::domain::value_objects::Checksum::new(checksum.to_string())?;
        Ok(u64::from(self.find_by_checksum(&checksum).await?.is_some()))
    }

    /// Every distinct content checksum referenced by a document.
    ///
    /// The startup sweep loads this set and removes every library blob whose
    /// hash is not in it.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn list_checksums(&self) -> Result<Vec<String>> {
        let mut checksums: Vec<String> = self
            .find_all()
            .await?
            .iter()
            .map(|document| document.checksum().as_str().to_string())
            .collect();
        checksums.sort();
        checksums.dedup();
        Ok(checksums)
    }

    /// The content checksum of one document.
    ///
    /// Deliberately narrow, like [`Self::find_file_path_by_id`]: deletion needs
    /// the checksum of a document that may never have been chunked, and
    /// loading the aggregate for one column would refuse such a document
    /// ("must have at least one chunk") and make it undeletable.
    ///
    /// # Errors
    ///
    /// - `AppError::NotFound` if no document has this id
    /// - `AppError::Database` if query fails
    async fn find_checksum_by_id(&self, document_id: &str) -> Result<String> {
        self.find_by_id(document_id)
            .await?
            .map(|document| document.checksum().as_str().to_string())
            .ok_or_else(|| {
                crate::shared::error::AppError::NotFound(format!(
                    "Document not found: {document_id}"
                ))
            })
    }

    /// Find library documents, most recently indexed first, one page at a time.
    ///
    /// The page is applied in SQL, so rows outside it are never materialized;
    /// no limit returns every row. A chat's attachments are not listed.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    async fn find_all_paginated(&self, page: Page) -> Result<Vec<Document>>;
}

/// Narrow metadata-only mutations on persisted documents (`record_accesses`,
/// `rename`) that update document columns without rewriting chunks, embeddings,
/// or tags.
///
/// Kept separate from [`DocumentRepositoryPort`] so read-only and narrow
/// adapters never inherit runtime `"not supported"` stubs (LSP).
#[async_trait]
pub trait DocumentMetadataMutationPort: Send + Sync {
    /// Increment access metadata once per distinct existing document without
    /// rewriting its chunks, embeddings or tags. Unknown ids are ignored.
    /// Persistent adapters perform the increment atomically so concurrent
    /// searches cannot overwrite each other's counts.
    async fn record_accesses(&self, document_ids: &[String]) -> Result<()>;

    /// Rename a document, touching only its metadata.
    ///
    /// Deliberately narrow. Renaming through the full aggregate `save()` path
    /// rewrites the document's children: the aggregate reconstructed for a
    /// rename carries no chunks, and the save deletes every existing chunk
    /// before inserting that empty set, cascading the embeddings away. The
    /// document then can't be loaded ("must have at least one chunk") and has
    /// silently vanished from search. A metadata-only edit must not go
    /// anywhere near child rows.
    ///
    /// # Errors
    ///
    /// - `AppError::NotFound` if no document has this id
    /// - `AppError::Database` if the update fails
    async fn rename(&self, document_id: &str, new_file_name: &str) -> Result<()>;
}

/// Combined port for document repositories supporting both lookups/lifecycle
/// ([`DocumentRepositoryPort`]) and metadata-only mutations
/// ([`DocumentMetadataMutationPort`]).
pub trait DocumentMetadataRepository:
    DocumentRepositoryPort + DocumentMetadataMutationPort
{
}

impl<T> DocumentMetadataRepository for T where
    T: DocumentRepositoryPort + DocumentMetadataMutationPort
{
}
