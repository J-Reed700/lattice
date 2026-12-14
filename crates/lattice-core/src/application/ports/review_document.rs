//! Reading document content for domain-agnostic Review.
//!
//! Decoupled from `indexing` and `files`: composition-root adapters combine
//! `ContentExtractionPort` and `DocumentRepositoryPort` to satisfy this port
//! for both on-disk files (plain text, Markdown, DOCX, PDF, etc.) and indexed
//! Library documents.

use crate::domain::git_review::DocumentSource;
use crate::shared::error::Result;
use async_trait::async_trait;
use std::path::Path;

/// Extracted text and metadata for a single reviewed document or file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDocumentContent {
    pub title: String,
    pub display_path: String,
    pub text: String,
    pub mime_type: Option<String>,
    pub binary: bool,
    pub size: u64,
}

/// Reads text content for non-Git review sources (single documents, document
/// comparisons, and folder files).
#[async_trait]
pub trait ReviewDocumentPort: Send + Sync {
    /// Read a [`DocumentSource`] (either a disk file or a Library document).
    async fn read_source(&self, source: &DocumentSource) -> Result<ReviewDocumentContent>;

    /// Read a file on disk, extracting text when supported or marking it
    /// `binary: true` when not representable as text.
    async fn read_disk_file(&self, path: &Path) -> Result<ReviewDocumentContent>;
}
