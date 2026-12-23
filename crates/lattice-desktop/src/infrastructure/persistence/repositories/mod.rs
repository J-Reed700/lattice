//! Repository implementations.
//!
//! This module contains standalone repositories and domain-scoped transactional
//! repository modules.

use chrono::{DateTime, Utc};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::timestamps::parse_db_timestamp;

pub mod document_scope;
pub mod file_library;
pub mod memory_ledger;
pub mod mentions;
pub use lattice_store::workspace_notes;

// Transaction-aware repository implementations (Tx modules)
pub mod chunk;
pub mod document;
pub mod downloaded_models;
pub mod embedding;
pub mod model;
pub mod model_file;
pub(crate) mod models_table_type;

// Shared repository support.
#[cfg(any(test, feature = "test-support"))]
pub mod mocks;
pub mod traits;
pub mod watched_files;

// Chunk removed - use lattice_core::domain::entities::chunk::Chunk (DDD)
pub use chunk::ChunkRepository;
// Document removed - use lattice_core::domain::entities::Document (DDD)
pub use document::SqliteDocumentRepository as DocumentRepository; // Repository only, not the old Document type

// Type aliases for DI container compatibility
pub type DocumentRepositoryImpl = DocumentRepository;
pub type ChunkRepositoryImpl = ChunkRepository;

/// A timestamp column a row must have, refused by name when it cannot be read.
fn parse_required_db_timestamp(value: &str, field_name: &str) -> Result<DateTime<Utc>> {
    parse_db_timestamp(value)
        .map_err(|_| AppError::InvalidData(format!("Invalid {} timestamp format", field_name)))
}
