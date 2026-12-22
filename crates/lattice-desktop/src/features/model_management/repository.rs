use sqlx::Row;

use super::cache_adapter::ModelCatalogStats;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;

pub async fn initialize_cache_schema(db: &Database) -> Result<(), AppError> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        r#"
            CREATE TABLE IF NOT EXISTS model_catalog_cache (
                query TEXT PRIMARY KEY,
                results_json TEXT NOT NULL,
                cached_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_model_catalog_cache_expires
            ON model_catalog_cache(expires_at);
            "#,
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to initialize cache schema: {}", e)))?;
    tx.commit().await?;

    Ok(())
}

pub async fn cached_results_json(
    db: &Database,
    cache_key: &str,
    now: i64,
) -> Result<Option<String>, AppError> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        r#"
            SELECT results_json, expires_at
            FROM model_catalog_cache
            WHERE query = ? AND expires_at > ?
            "#,
    )
    .bind(cache_key)
    .bind(now)
    .fetch_optional(&mut *read)
    .await
    .map_err(|e| AppError::Database(format!("Cache lookup failed: {}", e)))?;
    read.commit().await?;

    Ok(row.map(|row| row.get("results_json")))
}

pub async fn store_results_json(
    db: &Database,
    cache_key: &str,
    results_json: &str,
    now: i64,
    expires_at: i64,
) -> Result<(), AppError> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        r#"
            INSERT INTO model_catalog_cache (query, results_json, cached_at, expires_at)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(query) DO UPDATE SET
                results_json = excluded.results_json,
                cached_at = excluded.cached_at,
                expires_at = excluded.expires_at
            "#,
    )
    .bind(cache_key)
    .bind(results_json)
    .bind(now)
    .bind(expires_at)
    .execute(&mut *tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to store cache: {}", e)))?;
    tx.commit().await?;
    Ok(())
}

pub async fn delete_expired(db: &Database, now: i64) -> Result<u64, AppError> {
    let mut tx = db.begin_write().await?;
    let result = sqlx::query(
        r#"
            DELETE FROM model_catalog_cache
            WHERE expires_at <= ?
            "#,
    )
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to clear expired cache: {}", e)))?;
    tx.commit().await?;
    Ok(result.rows_affected())
}

pub async fn delete_all(db: &Database) -> Result<u64, AppError> {
    let mut tx = db.begin_write().await?;
    let result = sqlx::query("DELETE FROM model_catalog_cache")
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to clear cache: {}", e)))?;
    tx.commit().await?;
    Ok(result.rows_affected())
}

pub async fn cache_stats(db: &Database, now: i64) -> Result<ModelCatalogStats, AppError> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        r#"
            SELECT
                COUNT(*) as total_entries,
                COALESCE(SUM(CASE WHEN expires_at > ? THEN 1 ELSE 0 END), 0) as valid_entries,
                COALESCE(SUM(CASE WHEN expires_at <= ? THEN 1 ELSE 0 END), 0) as expired_entries
            FROM model_catalog_cache
            "#,
    )
    .bind(now)
    .bind(now)
    .fetch_one(&mut *read)
    .await
    .map_err(|e| AppError::Database(format!("Failed to get cache stats: {}", e)))?;
    read.commit().await?;

    let total_entries = row
        .try_get::<i64, _>("total_entries")
        .map_err(|e| AppError::Database(format!("Failed to decode total_entries: {}", e)))?;
    let valid_entries = row
        .try_get::<i64, _>("valid_entries")
        .map_err(|e| AppError::Database(format!("Failed to decode valid_entries: {}", e)))?;
    let expired_entries = row
        .try_get::<i64, _>("expired_entries")
        .map_err(|e| AppError::Database(format!("Failed to decode expired_entries: {}", e)))?;

    Ok(ModelCatalogStats {
        total_entries: total_entries.max(0) as u64,
        valid_entries: valid_entries.max(0) as u64,
        expired_entries: expired_entries.max(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cache_stats_returns_zeros_on_empty_table() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        let db = Database::new(pool);
        initialize_cache_schema(&db).await.unwrap();

        let stats = cache_stats(&db, 1_700_000_000).await.unwrap();
        assert_eq!(stats.total_entries, 0);
        assert_eq!(stats.valid_entries, 0);
        assert_eq!(stats.expired_entries, 0);
    }
}
