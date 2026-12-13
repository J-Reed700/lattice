//! # Document Mapper
//!
//! Maps between database models and domain entities for documents.
//!
//! This mapper implements the transformation layer between the anemic
//! database model (used by SQLx) and the rich domain entity.
//!
//! ## Architecture
//!
//! - **Domain Entity** (`domain::entities::Document`) - Rich model with business logic
//! - **DB Model** (defined in repository) - Anemic struct for database persistence
//! - **Mapper** - Converts between the two

use chrono::{DateTime, NaiveDateTime, Utc};
use lattice_core::domain::entities::document::{
    Category, Document as DomainDocument, DocumentStatus, Language, StoredDocument,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::types::{DocumentId, ValidatedFilePath};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Database model for documents.
///
/// This is an anemic data structure that mirrors the database schema.
/// It contains no business logic - only data transfer.
///
/// **Important**: This type should NEVER leak outside the infrastructure layer.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct DocumentModel {
    pub id: String,
    pub file_path: String,
    pub file_name: String,
    pub file_type: Option<String>,
    pub mime_type: Option<String>,
    pub size_bytes: i64,
    pub modified_at: String,
    pub indexed_at: String,
    pub checksum: String,
    pub status: String,
    pub error_message: Option<String>,
    // Extended metadata
    // SQLite types: TEXT, REAL (f64), INTEGER (i64)
    pub language: Option<String>,
    pub category: Option<String>,
    pub quality_score: Option<f64>, // SQLite REAL = f64
    pub access_count: Option<i64>,  // SQLite INTEGER = i64
    pub last_accessed_at: Option<String>,
    pub word_count: Option<i64>, // SQLite INTEGER = i64
    #[sqlx(default)]
    pub content: String,
    #[sqlx(default)]
    pub source_context: Option<String>,
}

/// Mapper for Document entity and database model.
///
/// Provides bidirectional conversion between domain entities and database models.
pub struct DocumentMapper;

impl DocumentMapper {
    /// Convert domain entity to database model.
    pub fn to_model(entity: &DomainDocument) -> DocumentModel {
        DocumentModel {
            id: entity.id().as_str().to_string(),
            file_path: entity.file_path().to_string_lossy().to_string(),
            file_name: entity.file_name().to_string(),
            file_type: entity.file_type().map(|s| s.to_string()),
            mime_type: Some(entity.mime_type().to_string()),
            size_bytes: entity.size_bytes(),
            modified_at: entity.modified_at().to_rfc3339(),
            indexed_at: entity.indexed_at().to_rfc3339(),
            checksum: entity.checksum().to_string(),
            status: entity.status().to_string(),
            error_message: entity.error_message().map(|s| s.to_string()),
            language: Some(entity.language().to_string()),
            category: Some(entity.category().to_string()),
            quality_score: Some(entity.quality_score() as f64), // Convert f32 -> f64 for SQLite
            access_count: Some(entity.access_count() as i64),   // Convert i32 -> i64 for SQLite
            last_accessed_at: entity.last_accessed_at().map(|dt| dt.to_rfc3339()),
            word_count: Some(entity.word_count() as i64), // Convert i32 -> i64 for SQLite
            source_context: entity
                .source_context()
                .map(|value| serde_json::json!(value).to_string()),
            content: entity.content().to_string(),
        }
    }

    /// Convert database model to domain entity.
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidData` if timestamps cannot be parsed
    /// - `AppError::InvalidData` if file path is invalid
    /// - `AppError::InvalidData` if status is invalid
    pub fn to_entity(model: &DocumentModel) -> Result<DomainDocument> {
        // Log start of parsing for diagnostics
        tracing::debug!(
            "Parsing document model: id={}, file_path={}, status={}",
            model.id,
            model.file_path,
            model.status
        );

        // Accept RFC3339, SQLite CURRENT_TIMESTAMP, and legacy Unix epoch seconds.
        let parse_timestamp = |ts: &str| -> Result<DateTime<Utc>> {
            if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                return Ok(dt.with_timezone(&Utc));
            }
            if let Ok(naive) = NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S") {
                return Ok(DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc));
            }
            if let Ok(secs) = ts.parse::<i64>() {
                if let Some(dt) = DateTime::from_timestamp(secs, 0) {
                    return Ok(dt);
                }
            }
            Err(AppError::InvalidData(format!("Invalid timestamp: {ts}")))
        };

        // Parse timestamps with nanosecond precision handling
        let modified_at = parse_timestamp(&model.modified_at).map_err(|e| {
            let err_msg = format!(
                "Invalid modified_at timestamp for doc {}: {} (value: {})",
                model.id, e, model.modified_at
            );
            tracing::error!("{}", err_msg);
            e
        })?;

        let indexed_at = parse_timestamp(&model.indexed_at).map_err(|e| {
            let err_msg = format!(
                "Invalid indexed_at timestamp for doc {}: {} (value: {})",
                model.id, e, model.indexed_at
            );
            tracing::error!("{}", err_msg);
            e
        })?;

        let id = DocumentId::from_string(model.id.clone()).map_err(|e| {
            let err_msg = format!("Invalid document ID: {} (value: {})", e, model.id);
            tracing::error!("{}", err_msg);
            AppError::InvalidData(err_msg)
        })?;

        let file_path = ValidatedFilePath::new(PathBuf::from(&model.file_path)).map_err(|e| {
            let err_msg = format!(
                "Invalid file path for doc {}: {} (value: {})",
                model.id, e, model.file_path
            );
            tracing::error!("{}", err_msg);
            AppError::InvalidData(err_msg)
        })?;

        let status = model.status.parse::<DocumentStatus>().map_err(|e| {
            let err_msg = format!(
                "Invalid status for doc {}: {} (value: {})",
                model.id, e, model.status
            );
            tracing::error!("{}", err_msg);
            AppError::InvalidData(err_msg)
        })?;

        let language = model
            .language
            .as_deref()
            .and_then(|value| value.parse::<Language>().ok())
            .unwrap_or(Language::Unknown);

        let category = model
            .category
            .as_deref()
            .and_then(|value| value.parse::<Category>().ok())
            .unwrap_or(Category::Uncategorized);

        let last_accessed_at = model
            .last_accessed_at
            .as_deref()
            .map(parse_timestamp)
            .transpose()?;

        let raw_access_count = model.access_count.unwrap_or(0);
        let access_count = i32::try_from(raw_access_count)
            .ok()
            .filter(|count| *count >= 0)
            .ok_or_else(|| {
                AppError::InvalidData(format!(
                    "Document {} access_count is outside the supported nonnegative range: {}",
                    model.id, raw_access_count
                ))
            })?;
        let raw_word_count = model.word_count.unwrap_or(0);
        let word_count = i32::try_from(raw_word_count)
            .ok()
            .filter(|count| *count >= 0)
            .ok_or_else(|| {
                AppError::InvalidData(format!(
                    "Document {} word_count is outside the supported nonnegative range: {}",
                    model.id, raw_word_count
                ))
            })?;

        let checksum =
            lattice_core::domain::value_objects::checksum::Checksum::new(model.checksum.clone())?;

        let mut entity = DomainDocument::with_id(StoredDocument {
            id,
            file_path,
            file_name: model.file_name.clone(),
            file_type: model.file_type.clone(),
            mime_type: model
                .mime_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            size_bytes: model.size_bytes,
            modified_at,
            indexed_at,
            checksum,
            status,
            error_message: model.error_message.clone(),
            language,
            category,
            quality_score: model.quality_score.unwrap_or(0.5) as f32, // Convert f64 -> f32 for domain
            access_count,
            last_accessed_at,
            word_count,
            content: model.content.clone(),
        });

        tracing::debug!(
            "Successfully parsed document: id={}, file_name={}",
            model.id,
            model.file_name
        );

        entity.set_source_context(
            model
                .source_context
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        );
        Ok(entity)
    }

    /// Convert a batch of database models to domain entities.
    ///
    /// Returns an error if any row cannot be represented in the domain model.
    pub fn to_entities(models: &[DocumentModel]) -> Result<Vec<DomainDocument>> {
        models.iter().map(Self::to_entity).collect()
    }

    /// Convert a batch of domain entities to database models.
    pub fn to_models(entities: &[DomainDocument]) -> Vec<DocumentModel> {
        entities.iter().map(Self::to_model).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nullable_columns_and_integer_last_accessed_at_decode_cleanly() {
        let model = DocumentModel {
            id: DocumentId::new().as_str().to_string(),
            file_path: "/tmp/example.txt".to_string(),
            file_name: "example.txt".to_string(),
            file_type: None,
            mime_type: None,
            size_bytes: 42,
            modified_at: "2026-01-02T03:04:05Z".to_string(),
            indexed_at: "2026-01-02 03:04:05".to_string(),
            checksum: "a".repeat(64),
            status: "indexed".to_string(),
            error_message: None,
            language: None,
            category: None,
            quality_score: None,
            access_count: None,
            last_accessed_at: Some("1700000000".to_string()),
            word_count: None,
            content: String::new(),
            source_context: None,
        };

        let entity = DocumentMapper::to_entity(&model).unwrap();
        assert_eq!(entity.mime_type(), "application/octet-stream");
        assert_eq!(*entity.language(), Language::Unknown);
        assert_eq!(*entity.category(), Category::Uncategorized);
        assert!((entity.quality_score() - 0.5).abs() < f32::EPSILON);
        assert_eq!(entity.access_count(), 0);
        assert_eq!(entity.word_count(), 0);
        assert_eq!(
            entity.last_accessed_at(),
            DateTime::from_timestamp(1_700_000_000, 0).as_ref()
        );
    }
}
