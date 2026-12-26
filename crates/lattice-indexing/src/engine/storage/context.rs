//! Contextualized chunk storage operations.

use super::checksum::calculate_checksum;
use crate::engine::error::{IndexingError, Result};
use chrono::Utc;
use lattice_core::domain::models::embedding_defaults::DEFAULT_EMBEDDING_MODEL_NAME;
use lattice_core::domain::ports::article_archive::ArticleArchive;
use lattice_core::domain::value_objects::ContextualizedChunk;
use lattice_core::shared::fs::path::path_to_string;
use lattice_core::shared::persistence::{Database, WriteTx};
use std::path::Path;
use uuid::Uuid;

/// File facts read before a write unit opens.
pub struct DocumentFacts {
    pub file_name: String,
    file_path: String,
    size_bytes: i64,
    modified_at_str: String,
    checksum: String,
}

/// Read the name, size, modification time and checksum of a document's file.
pub async fn read_document_facts(
    archive: &dyn ArticleArchive,
    path: &Path,
) -> Result<DocumentFacts> {
    let file_name = match archive
        .saved_article(path)
        .await
        .and_then(|article| article.title)
    {
        Some(title) => title,
        None => path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string(),
    };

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

    let modified_at_str = chrono::DateTime::from_timestamp(modified_at as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| {
            tracing::warn!("Invalid timestamp {}, using current time", modified_at);
            Utc::now().to_rfc3339()
        });

    Ok(DocumentFacts {
        file_name,
        file_path,
        size_bytes,
        modified_at_str,
        checksum,
    })
}

/// Helper to insert document metadata.
/// Upsert the document row and return the id the row **actually has**.
///
/// The distinction matters. `ON CONFLICT(file_path) DO UPDATE` deliberately
/// does not touch `id`, so re-indexing an existing file keeps that file's
/// original id and ignores the freshly-generated `doc_id` passed in. Callers
/// that kept using the generated id then wrote chunks referencing a document
/// that does not exist: the `DELETE FROM text_chunks WHERE document_id = ?`
/// matched nothing (stale chunks survived) and the chunk inserts hit
/// `FOREIGN KEY constraint failed`, rolling back the whole transaction. Every
/// re-index of a modified file failed, permanently, while search kept serving
/// the pre-edit content.
///
/// `RETURNING id` closes that gap: children are always bound to the surviving
/// row.
async fn insert_document_metadata(
    tx: &mut WriteTx,
    doc_id: &str,
    facts: &DocumentFacts,
    mime_type: &str,
) -> Result<String> {
    let indexed_at = Utc::now().to_rfc3339();

    // Non-macro form on purpose: `SQLX_OFFLINE=true`, and changing the SQL
    // inside a `query!` macro would require regenerating the offline cache.
    let actual_id: String = sqlx::query_scalar(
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
    .bind(doc_id)
    .bind(&facts.file_path)
    .bind(&facts.file_name)
    .bind(mime_type)
    .bind(facts.size_bytes)
    .bind(&facts.modified_at_str)
    .bind(&indexed_at)
    .bind(&facts.checksum)
    .fetch_one(&mut **tx)
    .await?;

    if actual_id != doc_id {
        tracing::debug!(
            generated = %doc_id,
            actual = %actual_id,
            path = %facts.file_path,
            "re-indexing existing document; binding chunks to the existing row id"
        );
    }

    Ok(actual_id)
}

/// Helper to insert chunks and embeddings using batched multi-row inserts.
async fn insert_chunks_and_embeddings(
    tx: &mut WriteTx,
    doc_id: &str,
    chunks: &[ContextualizedChunk],
    embeddings: &[Vec<f32>],
) -> Result<()> {
    use lattice_core::shared::persistence::bind_limit::rows_per_statement;
    use sqlx::QueryBuilder;

    sqlx::query("DELETE FROM text_chunks WHERE document_id = ?")
        .bind(doc_id)
        .execute(&mut **tx)
        .await?;

    if chunks.is_empty() {
        return Ok(());
    }
    if embeddings.len() < chunks.len() {
        return Err(IndexingError::InvalidData(format!(
            "Embedding index {} out of bounds",
            embeddings.len()
        )));
    }

    let chunk_ids: Vec<String> = (0..chunks.len())
        .map(|_| Uuid::new_v4().to_string())
        .collect();

    const CHUNK_ROWS_PER_INSERT: usize = rows_per_statement(8, 0);
    for (batch_idx, chunk_slice) in chunks.chunks(CHUNK_ROWS_PER_INSERT).enumerate() {
        let base = batch_idx * CHUNK_ROWS_PER_INSERT;
        let mut qb = QueryBuilder::new(
            "INSERT INTO text_chunks (id, document_id, content, contextualized_content, context_prefix, chunk_index, start_char, end_char) ",
        );
        qb.push_values(chunk_slice.iter().enumerate(), |mut b, (offset, chunk)| {
            let idx = base + offset;
            let chunk_id = chunk_ids.get(idx).map(String::as_str).unwrap_or_default();
            b.push_bind(chunk_id)
                .push_bind(doc_id)
                .push_bind(&chunk.original_content)
                .push_bind(&chunk.contextualized_content)
                .push_bind(&chunk.context_prefix)
                .push_bind(idx as i32)
                .push_bind(chunk.start_idx as i32)
                .push_bind(chunk.end_idx as i32);
        });
        qb.build().execute(&mut **tx).await?;
    }

    let created_at = Utc::now().to_rfc3339();
    const EMBEDDING_ROWS_PER_INSERT: usize = rows_per_statement(6, 0);
    for (batch_idx, id_slice) in chunk_ids.chunks(EMBEDDING_ROWS_PER_INSERT).enumerate() {
        let base = batch_idx * EMBEDDING_ROWS_PER_INSERT;
        let encoded: Vec<(String, &str, Vec<u8>, i32)> = id_slice
            .iter()
            .enumerate()
            .map(|(offset, chunk_id)| {
                let idx = base + offset;
                let embedding = embeddings.get(idx).ok_or_else(|| {
                    IndexingError::InvalidData(format!("Embedding index {idx} out of bounds"))
                })?;
                let embedding_bytes =
                    lattice_core::shared::persistence::embedding_encoding::encode_embedding(
                        embedding,
                    );
                // Canonical key so delete/rebuild/insert all agree — see
                // `embedding_encoding::vector_key`.
                let embedding_id =
                    lattice_core::shared::persistence::embedding_encoding::vector_key(chunk_id);
                Ok((
                    embedding_id,
                    chunk_id.as_str(),
                    embedding_bytes,
                    embedding.len() as i32,
                ))
            })
            .collect::<Result<Vec<_>>>()?;

        let mut qb = QueryBuilder::new(
            "INSERT INTO text_embeddings (id, chunk_id, embedding, model_name, dimension, created_at) ",
        );
        qb.push_values(
            encoded,
            |mut b, (embedding_id, chunk_id, embedding_bytes, dimension)| {
                b.push_bind(embedding_id)
                    .push_bind(chunk_id)
                    .push_bind(embedding_bytes)
                    .push_bind(DEFAULT_EMBEDDING_MODEL_NAME)
                    .push_bind(dimension)
                    .push_bind(&created_at);
            },
        );
        qb.build().execute(&mut **tx).await?;
    }

    Ok(())
}

/// Store document with contextualized chunks.
pub async fn store_document_with_context(
    db: &Database,
    archive: &dyn ArticleArchive,
    path: &Path,
    mime_type: &str,
    chunks: Vec<ContextualizedChunk>,
    embeddings: Vec<Vec<f32>>,
) -> Result<String> {
    if chunks.len() != embeddings.len() {
        return Err(IndexingError::InvalidConfig(format!(
            "Chunks and embeddings must have same length: {} chunks vs {} embeddings",
            chunks.len(),
            embeddings.len()
        )));
    }

    let facts = read_document_facts(archive, path).await?;
    let mut tx = db.begin_write().await?;
    let doc_id = Uuid::new_v4().to_string();

    let doc_id = insert_document_metadata(&mut tx, &doc_id, &facts, mime_type).await?;
    insert_chunks_and_embeddings(&mut tx, &doc_id, &chunks, &embeddings).await?;

    tx.commit().await?;

    Ok(doc_id)
}

/// Store document with context and file ID.
pub async fn store_document_with_context_and_file(
    db: &Database,
    archive: &dyn ArticleArchive,
    path: &Path,
    _file_id: &str,
    mime_type: &str,
    chunks: Vec<ContextualizedChunk>,
    embeddings: Vec<Vec<f32>>,
) -> Result<String> {
    if chunks.len() != embeddings.len() {
        return Err(IndexingError::InvalidConfig(format!(
            "Chunks and embeddings must have same length: {} chunks vs {} embeddings",
            chunks.len(),
            embeddings.len()
        )));
    }

    let facts = read_document_facts(archive, path).await?;
    let mut tx = db.begin_write().await?;
    let doc_id = Uuid::new_v4().to_string();

    let doc_id = insert_document_metadata(&mut tx, &doc_id, &facts, mime_type).await?;
    insert_chunks_and_embeddings(&mut tx, &doc_id, &chunks, &embeddings).await?;

    tx.commit().await?;

    Ok(doc_id)
}

/// Store document with context using external transaction.
pub async fn store_document_with_context_and_file_tx(
    tx: &mut WriteTx,
    facts: &DocumentFacts,
    _file_id: &str,
    mime_type: &str,
    chunks: Vec<ContextualizedChunk>,
    embeddings: Vec<Vec<f32>>,
) -> Result<String> {
    if chunks.len() != embeddings.len() {
        return Err(IndexingError::InvalidConfig(format!(
            "Chunks and embeddings must have same length: {} chunks vs {} embeddings",
            chunks.len(),
            embeddings.len()
        )));
    }

    let doc_id = Uuid::new_v4().to_string();

    let doc_id = insert_document_metadata(tx, &doc_id, facts, mime_type).await?;
    insert_chunks_and_embeddings(tx, &doc_id, &chunks, &embeddings).await?;

    Ok(doc_id)
}
