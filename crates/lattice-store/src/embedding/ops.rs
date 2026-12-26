//! Embedding Repository Operations
//!
//! Generic SQL operations for embedding persistence that work with any SQLite executor.
//! These functions can be used with both connection pools and transactions.

use super::mapper::{EmbeddingDTO, EmbeddingMapper};
use chrono::{DateTime, Utc};
use lattice_core::domain::entities::Embedding as DomainEmbedding;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::bind_limit::rows_per_statement;
use lattice_core::shared::persistence::timestamps::parse_db_timestamp;
use lattice_core::shared::persistence::WriteTx;
use sqlx::SqliteConnection;

// Database row struct for embedding queries
#[derive(Debug, sqlx::FromRow)]
struct EmbeddingRow {
    chunk_id: String,
    embedding: Vec<u8>,
    model_name: String,
    dimension: i64,
    created_at: String,
}

fn parse_embedding_timestamp(value: &str) -> Result<DateTime<Utc>> {
    parse_db_timestamp(value).map_err(AppError::Parsing)
}

fn validate_persisted_vector(vector: &[f32], dimension: i64) -> Result<()> {
    if dimension < 0
        || vector.len() != dimension as usize
        || vector.iter().any(|value| !value.is_finite())
    {
        return Err(AppError::InvalidState(
            "Persisted embedding has an invalid dimension or non-finite value".into(),
        ));
    }
    Ok(())
}

pub async fn save(tx: &mut WriteTx, entity: &DomainEmbedding, vector: Vec<f32>) -> Result<()> {
    EmbeddingMapper::validate_dimension(entity, &vector)?;

    let dto = EmbeddingMapper::to_dto(entity, vector);

    let embedding_bytes =
        lattice_core::shared::persistence::embedding_encoding::encode_embedding(&dto.embedding);

    let id = format!("emb_{}", dto.chunk_id);
    let dimension = dto.dimension as i32;
    let created_at = dto.computed_at.to_rfc3339();

    sqlx::query!(
        r#"
        INSERT INTO text_embeddings (id, chunk_id, embedding, model_name, dimension, created_at)
        VALUES (?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            chunk_id = excluded.chunk_id,
            embedding = excluded.embedding,
            model_name = excluded.model_name,
            dimension = excluded.dimension,
            created_at = excluded.created_at
        "#,
        id,
        dto.chunk_id,
        embedding_bytes,
        dto.model_name,
        dimension,
        created_at
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to save embedding: {}", e)))?;

    Ok(())
}

pub async fn save_batch(tx: &mut WriteTx, entries: &[(DomainEmbedding, Vec<f32>)]) -> Result<()> {
    use sqlx::QueryBuilder;
    use std::time::Instant;
    use tracing::info;

    if entries.is_empty() {
        return Ok(());
    }

    let start = Instant::now();

    const EMBEDDING_BATCH_SIZE: usize = rows_per_statement(6, 0);

    // Validate the whole input before writing any rows, then encode only one
    // SQL batch at a time to avoid holding a second copy of every vector.
    for (entity, vector) in entries {
        EmbeddingMapper::validate_dimension(entity, vector)?;
    }

    let total_count = entries.len();
    let batch_count = total_count.div_ceil(EMBEDDING_BATCH_SIZE);
    for chunk in entries.chunks(EMBEDDING_BATCH_SIZE) {
        let batch: Vec<_> = chunk
            .iter()
            .map(|(entity, vector)| {
                let embedding_bytes =
                    lattice_core::shared::persistence::embedding_encoding::encode_embedding(vector);
                let chunk_id = entity.chunk_id().to_string();
                let id = format!("emb_{chunk_id}");
                let model_name = entity.model_name().to_string();
                let dimension = entity.dimension() as i32;
                let created_at = entity.computed_at().to_rfc3339();
                (
                    id,
                    chunk_id,
                    embedding_bytes,
                    model_name,
                    dimension,
                    created_at,
                )
            })
            .collect();
        let mut query_builder = QueryBuilder::new(
            "INSERT INTO text_embeddings (id, chunk_id, embedding, model_name, dimension, created_at) "
        );

        query_builder.push_values(batch, |mut b, row| {
            b.push_bind(row.0) // id
                .push_bind(row.1) // chunk_id
                .push_bind(row.2) // embedding_bytes
                .push_bind(row.3) // model_name
                .push_bind(row.4) // dimension
                .push_bind(row.5); // created_at
        });

        query_builder.push(
            " ON CONFLICT(id) DO UPDATE SET \
             chunk_id = excluded.chunk_id, \
             embedding = excluded.embedding, \
             model_name = excluded.model_name, \
             dimension = excluded.dimension, \
             created_at = excluded.created_at",
        );

        query_builder
            .build()
            .execute(&mut **tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to insert embedding batch: {}", e)))?;
    }

    let elapsed = start.elapsed();
    let embeddings_per_second = if elapsed.as_secs_f64() > 0.0 {
        total_count as f64 / elapsed.as_secs_f64()
    } else {
        0.0
    };

    info!(
        duration_ms = elapsed.as_millis(),
        embedding_count = total_count,
        batch_count = batch_count,
        batch_size = EMBEDDING_BATCH_SIZE,
        embeddings_per_second = format!("{:.1}", embeddings_per_second),
        "Embeddings saved successfully using bulk INSERT"
    );

    Ok(())
}

pub async fn find_by_chunk_id(
    conn: &mut SqliteConnection,
    chunk_id: &str,
) -> Result<Option<(DomainEmbedding, Vec<f32>)>> {
    let record = sqlx::query_as::<_, EmbeddingRow>(
        r#"
        SELECT chunk_id, embedding, model_name, dimension, created_at
        FROM text_embeddings
        WHERE chunk_id = ?
        "#,
    )
    .bind(chunk_id)
    .fetch_optional(conn)
    .await
    .map_err(|e| AppError::Database(format!("Failed to find embedding: {}", e)))?;

    match record {
        Some(rec) => {
            let vector: Vec<f32> =
                lattice_core::shared::persistence::embedding_encoding::decode_embedding(
                    &rec.embedding,
                )?;
            validate_persisted_vector(&vector, rec.dimension)?;

            let computed_at = parse_embedding_timestamp(&rec.created_at)?;

            let dto = EmbeddingDTO {
                chunk_id: rec.chunk_id,
                embedding: vector,
                model_name: rec.model_name,
                dimension: rec.dimension as usize,
                computed_at,
                model_version: None,
            };

            let entity = EmbeddingMapper::from_dto(&dto)?;
            Ok(Some((entity, dto.embedding)))
        }
        None => Ok(None),
    }
}

/// Returns only the `chunk_id`s that have embeddings for `document_id`,
/// avoiding fetching and decoding full embedding BLOBs.
pub async fn find_chunk_ids_by_document_id(
    conn: &mut SqliteConnection,
    document_id: &str,
) -> Result<Vec<String>> {
    sqlx::query_scalar(
        r#"
        SELECT e.chunk_id
        FROM text_embeddings e
        INNER JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        ORDER BY c.chunk_index ASC
        "#,
    )
    .bind(document_id)
    .fetch_all(conn)
    .await
    .map_err(|e| AppError::Database(format!("Failed to find embedding chunk ids: {e}")))
}

pub async fn find_by_document_id(
    conn: &mut SqliteConnection,
    document_id: &str,
) -> Result<Vec<(DomainEmbedding, Vec<f32>)>> {
    let records = sqlx::query_as::<_, EmbeddingRow>(
        r#"
        SELECT e.chunk_id, e.embedding, e.model_name, e.dimension, e.created_at
        FROM text_embeddings e
        INNER JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        ORDER BY c.chunk_index ASC
        "#,
    )
    .bind(document_id)
    .fetch_all(conn)
    .await
    .map_err(|e| AppError::Database(format!("Failed to find embeddings: {}", e)))?;

    let mut results = Vec::new();
    for rec in records {
        let vector: Vec<f32> =
            lattice_core::shared::persistence::embedding_encoding::decode_embedding(
                &rec.embedding,
            )?;
        validate_persisted_vector(&vector, rec.dimension)?;

        let computed_at = parse_embedding_timestamp(&rec.created_at)?;

        let dto = EmbeddingDTO {
            chunk_id: rec.chunk_id,
            embedding: vector,
            model_name: rec.model_name,
            dimension: rec.dimension as usize,
            computed_at,
            model_version: None,
        };

        let entity = EmbeddingMapper::from_dto(&dto)?;
        results.push((entity, dto.embedding));
    }

    Ok(results)
}

pub async fn vectors_by_document_ids(
    conn: &mut SqliteConnection,
    document_ids: &[String],
) -> Result<lattice_core::application::ports::embedding_repository_port::DocumentVectors> {
    use futures::TryStreamExt;
    let mut vectors =
        lattice_core::application::ports::embedding_repository_port::DocumentVectors::new();
    if document_ids.is_empty() {
        return Ok(vectors);
    }
    // Stream blobs so only one encoded row is kept beside the decoded vectors.
    let mut rows = sqlx::query_as::<_, (String, Vec<u8>, i64)>(
        "SELECT c.document_id,e.embedding,e.dimension FROM text_chunks c
         JOIN text_embeddings e ON e.chunk_id=c.id
         WHERE c.document_id IN (SELECT value FROM json_each(?))
         ORDER BY c.document_id,c.chunk_index",
    )
    .bind(serde_json::to_string(document_ids)?)
    .fetch(conn);
    while let Some((id, blob, dimension)) = rows.try_next().await? {
        let vector =
            lattice_core::shared::persistence::embedding_encoding::decode_embedding(&blob)?;
        validate_persisted_vector(&vector, dimension)?;
        vectors.entry(id).or_default().push(vector);
    }
    Ok(vectors)
}

pub async fn delete_by_chunk_id(tx: &mut WriteTx, chunk_id: &str) -> Result<()> {
    sqlx::query!(
        r#"DELETE FROM text_embeddings WHERE chunk_id = ?"#,
        chunk_id
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to delete embedding: {}", e)))?;

    Ok(())
}

pub async fn delete_by_document_id(tx: &mut WriteTx, document_id: &str) -> Result<()> {
    sqlx::query(
        r#"
        DELETE FROM text_embeddings
        WHERE chunk_id IN (
            SELECT id FROM text_chunks WHERE document_id = ?
        )
        "#,
    )
    .bind(document_id)
    .execute(&mut **tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to delete embeddings: {}", e)))?;

    Ok(())
}

pub async fn count(conn: &mut SqliteConnection) -> Result<i64> {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM text_embeddings")
        .fetch_one(conn)
        .await
        .map_err(|e| AppError::Database(format!("Failed to count embeddings: {}", e)))
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn parse_embedding_timestamp_accepts_rfc3339_and_sqlite_format() {
        let rfc = parse_embedding_timestamp("2026-03-04T19:53:19Z").unwrap();
        assert_eq!(rfc.to_rfc3339(), "2026-03-04T19:53:19+00:00");

        let sqlite = parse_embedding_timestamp("2026-03-04 19:53:19").unwrap();
        assert_eq!(sqlite.to_rfc3339(), "2026-03-04T19:53:19+00:00");

        assert!(matches!(
            parse_embedding_timestamp("not-a-timestamp"),
            Err(AppError::Parsing(_))
        ));
    }
}
