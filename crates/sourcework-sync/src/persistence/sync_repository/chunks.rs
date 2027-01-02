//! Content-addressed encrypted chunk persistence backed by `encrypted_chunks`.

use super::PgSyncRepository;
use crate::error::{AppError, AppResult};
use crate::sync::repository::{ChunkPutOutcome, StoredChunk};

#[derive(sqlx::FromRow)]
struct ChunkRow {
    chunk_hash: String,
    ciphertext: Vec<u8>,
    byte_len: i32,
}

impl PgSyncRepository {
    pub(super) async fn put_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
        ciphertext: Vec<u8>,
    ) -> AppResult<ChunkPutOutcome> {
        let byte_len = ciphertext.len();
        let byte_len_i32 = i32::try_from(byte_len).map_err(|_| {
            AppError::Validation("encrypted chunk exceeds maximum supported size".to_string())
        })?;

        let result = sqlx::query(
            r#"
            INSERT INTO encrypted_chunks (user_id, chunk_hash, ciphertext, byte_len)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (user_id, chunk_hash) DO NOTHING
            "#,
        )
        .bind(user_id)
        .bind(chunk_hash)
        .bind(&ciphertext)
        .bind(byte_len_i32)
        .execute(&self.pool)
        .await?;

        Ok(ChunkPutOutcome {
            chunk_hash: chunk_hash.to_string(),
            byte_len,
            created: result.rows_affected() > 0,
        })
    }

    pub(super) async fn get_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<StoredChunk>> {
        let row = sqlx::query_as::<_, ChunkRow>(
            r#"
            SELECT chunk_hash, ciphertext, byte_len
            FROM encrypted_chunks
            WHERE user_id = $1 AND chunk_hash = $2
            "#,
        )
        .bind(user_id)
        .bind(chunk_hash)
        .fetch_optional(&self.pool)
        .await?;

        row.map(|item| {
            let byte_len = usize::try_from(item.byte_len).map_err(|_| {
                AppError::Internal("negative encrypted chunk byte_len in database".to_string())
            })?;
            Ok(StoredChunk {
                chunk_hash: item.chunk_hash,
                ciphertext: item.ciphertext,
                byte_len,
            })
        })
        .transpose()
    }

    pub(super) async fn head_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<usize>> {
        let byte_len = sqlx::query_scalar::<_, i32>(
            r#"
            SELECT byte_len
            FROM encrypted_chunks
            WHERE user_id = $1 AND chunk_hash = $2
            "#,
        )
        .bind(user_id)
        .bind(chunk_hash)
        .fetch_optional(&self.pool)
        .await?;

        byte_len
            .map(|len| {
                usize::try_from(len).map_err(|_| {
                    AppError::Internal("negative encrypted chunk byte_len in database".to_string())
                })
            })
            .transpose()
    }
}
