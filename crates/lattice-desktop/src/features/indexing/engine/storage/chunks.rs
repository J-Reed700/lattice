//! Text chunk and embedding storage operations.

use super::checksum::calculate_checksum;
use crate::features::indexing::engine::chunker::TextChunk;
use crate::features::indexing::engine::error::{IndexingError, Result};
use crate::infrastructure::persistence::repositories::mentions::{
    ExtractedMention, MentionRepository,
};
use chrono::Utc;
use lattice_core::domain::models::embedding_defaults::DEFAULT_EMBEDDING_MODEL_NAME;
use lattice_core::shared::fs::path::path_to_string;
use lattice_core::shared::persistence::bind_limit::rows_per_statement;
use lattice_core::shared::persistence::embedding_encoding::{encode_embedding, vector_key};
use lattice_core::shared::persistence::{Database, WriteTx};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Type alias for a single chunked document (path, mime_type, chunks, embeddings).
pub type ChunkedDocument = (PathBuf, String, Vec<TextChunk>, Vec<Vec<f32>>);

/// Type alias for multiple chunked documents.
pub type ChunkedDocuments = Vec<ChunkedDocument>;

/// SQLite's `SQLITE_MAX_VARIABLE_NUMBER` caps bound parameters per statement
/// (6 columns per `text_chunks` and `text_embeddings` row).
const CHUNK_INSERT_BATCH_ROWS: usize = rows_per_statement(6, 0);

/// Documents committed per SQLite write transaction in `batch_store_documents`.
/// Keeps each write-lock hold brief so interactive writes (chat, notes,
/// settings) can interleave between indexing batches via `WriteTurns`.
const DOCS_PER_WRITE_TX: usize = 32;

struct PreparedDocument {
    file_name: String,
    file_path: String,
    mime_type: String,
    size_bytes: i64,
    modified_at: u64,
    checksum: String,
    chunks: Vec<TextChunk>,
    embeddings: Vec<Vec<f32>>,
    mentions: Vec<ExtractedMention>,
}

fn extract_document_mentions(chunks: &[TextChunk]) -> Vec<ExtractedMention> {
    if chunks.is_empty() {
        return Vec::new();
    }
    let total_len: usize = chunks
        .iter()
        .map(|chunk| chunk.text.len())
        .sum::<usize>()
        .saturating_add(chunks.len().saturating_sub(1));
    let mut full_text = String::with_capacity(total_len);
    for (idx, chunk) in chunks.iter().enumerate() {
        if idx > 0 {
            full_text.push(' ');
        }
        full_text.push_str(&chunk.text);
    }
    MentionRepository::extract_mentions(&full_text)
}

async fn prepare_document(
    path: &Path,
    mime_type: String,
    chunks: Vec<TextChunk>,
    embeddings: Vec<Vec<f32>>,
) -> Result<PreparedDocument> {
    if chunks.len() != embeddings.len() {
        return Err(IndexingError::InvalidConfig(format!(
            "Chunks and embeddings must have same length: {} chunks vs {} embeddings",
            chunks.len(),
            embeddings.len()
        )));
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();
    let file_path = path_to_string(path).map_err(|e| IndexingError::FileRead {
        path: path.display().to_string(),
        reason: format!("Invalid path encoding: {}", e),
    })?;

    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|e| IndexingError::FileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;

    let size_bytes = metadata.len() as i64;

    let modified_at = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let checksum = calculate_checksum(path).await?;
    // Run mention regex extraction before acquiring the global SQLite write lock.
    let mentions = extract_document_mentions(&chunks);

    Ok(PreparedDocument {
        file_name,
        file_path,
        mime_type,
        size_bytes,
        modified_at,
        checksum,
        chunks,
        embeddings,
        mentions,
    })
}

async fn insert_document_in_tx(tx: &mut WriteTx, prepared: &PreparedDocument) -> Result<String> {
    let doc_id = Uuid::new_v4().to_string();
    let indexed_at = Utc::now().to_rfc3339();
    let modified_at_str = chrono::DateTime::from_timestamp(prepared.modified_at as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| {
            tracing::warn!(
                "Invalid timestamp {}, using current time",
                prepared.modified_at
            );
            indexed_at.clone()
        });

    // `RETURNING id` because the upsert's DO UPDATE branch keeps the row's
    // original id. Re-indexing a modified file otherwise bound chunks to a
    // freshly-generated UUID that no document row has, so the delete below
    // matched nothing and the chunk inserts died on a foreign-key violation.
    // Non-macro form to avoid regenerating the offline sqlx cache.
    let doc_id: String = sqlx::query_scalar(
        r#"
        INSERT INTO documents (
            id, file_path, file_name, mime_type,
            size_bytes, modified_at, indexed_at,
            checksum, status
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'indexed')
        ON CONFLICT(file_path) DO UPDATE SET
            indexed_at = excluded.indexed_at,
            checksum = excluded.checksum,
            status = 'indexed',
            updated_at = CURRENT_TIMESTAMP
        RETURNING id
        "#,
    )
    .bind(&doc_id)
    .bind(&prepared.file_path)
    .bind(&prepared.file_name)
    .bind(&prepared.mime_type)
    .bind(prepared.size_bytes)
    .bind(&modified_at_str)
    .bind(&indexed_at)
    .bind(&prepared.checksum)
    .fetch_one(&mut **tx)
    .await?;

    sqlx::query("DELETE FROM text_chunks WHERE document_id = ?")
        .bind(&doc_id)
        .execute(&mut **tx)
        .await?;

    let chunk_rows: Vec<(String, i32, &TextChunk, &[f32])> = prepared
        .chunks
        .iter()
        .zip(prepared.embeddings.iter())
        .enumerate()
        .map(|(idx, (chunk, embedding))| {
            (
                Uuid::new_v4().to_string(),
                idx as i32,
                chunk,
                embedding.as_slice(),
            )
        })
        .collect();

    for batch in chunk_rows.chunks(CHUNK_INSERT_BATCH_ROWS) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "INSERT INTO text_chunks (id, document_id, content, chunk_index, start_char, end_char) ",
        );
        query.push_values(batch, |mut builder, (chunk_id, chunk_index, chunk, _)| {
            builder
                .push_bind(chunk_id)
                .push_bind(&doc_id)
                .push_bind(&chunk.text)
                .push_bind(*chunk_index)
                .push_bind(chunk.start_idx as i32)
                .push_bind(chunk.end_idx as i32);
        });
        query.build().execute(&mut **tx).await?;
    }

    for batch in chunk_rows.chunks(CHUNK_INSERT_BATCH_ROWS) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "INSERT INTO text_embeddings (id, chunk_id, embedding, model_name, dimension, created_at) ",
        );
        query.push_values(batch, |mut builder, (chunk_id, _, _, embedding)| {
            // Canonical key so delete/rebuild/insert all agree — see
            // `embedding_encoding::vector_key`.
            let embedding_id = vector_key(chunk_id);
            let embedding_bytes = encode_embedding(embedding);
            builder
                .push_bind(embedding_id)
                .push_bind(chunk_id)
                .push_bind(embedding_bytes)
                .push_bind(DEFAULT_EMBEDDING_MODEL_NAME)
                .push_bind(embedding.len() as i32)
                .push_bind(&indexed_at);
        });
        query.build().execute(&mut **tx).await?;
    }

    MentionRepository::store_extracted_mentions_in(tx, &doc_id, &prepared.mentions)
        .await
        .map_err(|e| IndexingError::InvalidData(format!("mentions for {doc_id}: {e}")))?;

    Ok(doc_id)
}

/// Store a document with text chunks and embeddings.
pub async fn store_document(
    db: &Database,
    path: &Path,
    mime_type: &str,
    chunks: Vec<TextChunk>,
    embeddings: Vec<Vec<f32>>,
) -> Result<String> {
    let prepared = prepare_document(path, mime_type.to_string(), chunks, embeddings).await?;
    let mut tx = db.begin_write().await?;
    let doc_id = insert_document_in_tx(&mut tx, &prepared).await?;
    tx.commit().await?;
    Ok(doc_id)
}

/// Store multiple documents in batch, preparing file metadata, checksums, and
/// mentions before opening each bounded SQLite write transaction.
pub async fn batch_store_documents(
    db: &Database,
    documents: ChunkedDocuments,
) -> Result<Vec<String>> {
    if documents.is_empty() {
        return Ok(Vec::new());
    }
    let mut doc_ids = Vec::with_capacity(documents.len());
    let mut iter = documents.into_iter().peekable();

    while iter.peek().is_some() {
        let mut prepared_batch = Vec::with_capacity(DOCS_PER_WRITE_TX);
        for (path, mime_type, chunks, embeddings) in iter.by_ref().take(DOCS_PER_WRITE_TX) {
            prepared_batch.push(prepare_document(&path, mime_type, chunks, embeddings).await?);
        }
        let mut tx = db.begin_write().await?;
        for prepared in &prepared_batch {
            doc_ids.push(insert_document_in_tx(&mut tx, prepared).await?);
        }
        tx.commit().await?;
    }

    Ok(doc_ids)
}
