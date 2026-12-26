//! In-memory `MockDocumentRepository` over the DDD document ports.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::RwLock;

use lattice_core::application::ports::{
    DocumentRepository, DocumentRepositoryPort, RepositoryPort,
};
use lattice_core::domain::entities::Document;
use lattice_core::shared::error::{AppError, Result};

/// Mock document repository for testing with DDD ports.
///
/// Implements `RepositoryPort<Document>`, `DocumentRepositoryPort`, and
/// `DocumentRepository` for comprehensive testing without database dependencies.
pub struct MockDocumentRepository {
    documents: Arc<RwLock<HashMap<String, Document>>>,
    paths: Arc<RwLock<HashMap<String, String>>>, // file_path -> id
}

impl MockDocumentRepository {
    /// Create a new mock document repository
    pub fn new() -> Self {
        Self {
            documents: Arc::new(RwLock::new(HashMap::new())),
            paths: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Add a document to the mock repository for testing
    pub fn add_document(&self, doc: Document) {
        let id = doc.id().as_str().to_string();
        let path = doc.file_path().to_string_lossy().to_string();
        self.documents.write().insert(id.clone(), doc);
        self.paths.write().insert(path, id);
    }

    /// Clear all documents
    pub fn clear(&self) {
        self.documents.write().clear();
        self.paths.write().clear();
    }

    /// Get document count
    pub fn len(&self) -> usize {
        self.documents.read().len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.documents.read().is_empty()
    }
}

impl Default for MockDocumentRepository {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl RepositoryPort<Document> for MockDocumentRepository {
    async fn find_by_id(&self, id: &str) -> Result<Option<Document>> {
        Ok(self.documents.read().get(id).cloned())
    }

    async fn find_all(&self) -> Result<Vec<Document>> {
        let mut docs: Vec<_> = self.documents.read().values().cloned().collect();
        docs.sort_by(|a, b| a.file_path().cmp(b.file_path()));
        Ok(docs)
    }

    async fn save(&self, entity: &Document) -> Result<()> {
        let id = entity.id().as_str().to_string();
        let path = entity.file_path().to_string_lossy().to_string();
        self.documents.write().insert(id.clone(), entity.clone());
        self.paths.write().insert(path, id);
        Ok(())
    }

    async fn save_batch(&self, entities: &[Document]) -> Result<()> {
        for entity in entities {
            self.save(entity).await?;
        }
        Ok(())
    }

    async fn delete(&self, id: &str) -> Result<()> {
        if let Some(doc) = self.documents.write().remove(id) {
            let path = doc.file_path().to_string_lossy().to_string();
            self.paths.write().remove(&path);
        }
        Ok(())
    }

    async fn delete_batch(&self, ids: &[&str]) -> Result<()> {
        for id in ids {
            <Self as RepositoryPort<Document>>::delete(self, id).await?;
        }
        Ok(())
    }

    async fn count(&self) -> Result<usize> {
        Ok(self.documents.read().len())
    }

    async fn exists(&self, id: &str) -> Result<bool> {
        Ok(self.documents.read().contains_key(id))
    }
}

#[async_trait]
impl DocumentRepositoryPort for MockDocumentRepository {
    async fn find_file_path_by_id(&self, document_id: &str) -> Result<String> {
        self.documents
            .read()
            .get(document_id)
            .map(|doc| doc.file_path().to_string_lossy().to_string())
            .ok_or_else(|| AppError::NotFound(format!("Document not found: {}", document_id)))
    }

    async fn document_exists(&self, document_id: &str) -> Result<bool> {
        Ok(self.documents.read().contains_key(document_id))
    }

    async fn find_id_by_path(&self, file_path: &str) -> Result<Option<String>> {
        Ok(self.paths.read().get(file_path).cloned())
    }

    async fn delete(&self, document_id: &str) -> Result<()> {
        RepositoryPort::delete(self, document_id).await
    }

    async fn delete_and_release_blob(&self, document_id: &str) -> Result<()> {
        <Self as DocumentRepositoryPort>::delete(self, document_id).await
    }

    async fn find_by_checksum(
        &self,
        checksum: &lattice_core::domain::value_objects::Checksum,
    ) -> Result<Option<lattice_core::domain::entities::Document>> {
        let docs = self.documents.read();
        for doc in docs.values() {
            if doc.checksum().as_str() == checksum.as_str() {
                return Ok(Some(doc.clone()));
            }
        }
        Ok(None)
    }

    async fn count_documents(&self) -> Result<i64> {
        Ok(self.documents.read().len() as i64)
    }

    async fn count_chunks(&self) -> Result<i64> {
        let docs = self.documents.read();
        let total: usize = docs.values().map(|doc| doc.chunks().len()).sum();
        Ok(total as i64)
    }

    async fn find_all_paginated(
        &self,
        page: lattice_core::shared::persistence::Page,
    ) -> Result<Vec<Document>> {
        let mut docs: Vec<_> = self.documents.read().values().cloned().collect();
        docs.sort_by(|a, b| a.file_path().cmp(b.file_path()));
        Ok(docs
            .into_iter()
            .skip(page.offset() as usize)
            .take(page.limit().map_or(usize::MAX, |limit| limit as usize))
            .collect())
    }

    async fn count_by_checksum(&self, checksum: &str) -> Result<u64> {
        let docs = self.documents.read();
        Ok(docs
            .values()
            .filter(|doc| doc.checksum().as_str() == checksum)
            .count() as u64)
    }

    async fn list_checksums(&self) -> Result<Vec<String>> {
        let docs = self.documents.read();
        let mut checksums: Vec<String> = docs
            .values()
            .map(|doc| doc.checksum().as_str().to_string())
            .collect();
        checksums.sort();
        checksums.dedup();
        Ok(checksums)
    }

    async fn find_checksum_by_id(&self, document_id: &str) -> Result<String> {
        self.documents
            .read()
            .get(document_id)
            .map(|doc| doc.checksum().as_str().to_string())
            .ok_or_else(|| AppError::NotFound(format!("Document not found: {document_id}")))
    }
}

impl DocumentRepository for MockDocumentRepository {}
