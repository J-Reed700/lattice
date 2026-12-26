use super::DownloadSaga;
use crate::features::download::events::model_download_events::{
    FileDownloadCompletedEvent, FileDownloadFailedEvent,
};
use crate::infrastructure::events::event_bus::EventBus;
use crate::infrastructure::persistence::repositories::downloaded_models::DownloadedModelRepository;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

async fn saga_with_downloading_file() -> (DownloadSaga, sqlx::SqlitePool) {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    sqlx::query(
        "INSERT INTO models (id, model_name, model_id, base_path, model_type, architecture, status)
         VALUES ('row-1', 'embed', 'embed', '/tmp/embed', 'embedding', 'bert', 'downloading')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO model_files
             (id, model_id, file_name, file_path, relative_path, size_bytes, download_url, status)
         VALUES ('file-1', 'embed', 'model.safetensors', '/tmp/embed/model.safetensors',
                 'model.safetensors', 7, 'https://example.com', 'downloading')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let saga = DownloadSaga::new(
        Arc::new(EventBus::new()),
        db.clone(),
        Arc::new(DownloadedModelRepository::new(db)),
    );
    (saga, pool)
}

async fn statuses(pool: &sqlx::SqlitePool) -> (String, String) {
    let model = sqlx::query_scalar("SELECT status FROM models WHERE id = 'row-1'")
        .fetch_one(pool)
        .await
        .unwrap();
    let file = sqlx::query_scalar("SELECT status FROM model_files WHERE id = 'file-1'")
        .fetch_one(pool)
        .await
        .unwrap();
    (model, file)
}

#[tokio::test]
async fn a_completion_whose_record_cannot_be_saved_leaves_the_download_unfinished() {
    let (saga, pool) = saga_with_downloading_file().await;
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_record BEFORE UPDATE ON models
         WHEN NEW.storage_path IS NOT OLD.storage_path
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();

    let result = saga
        .handle_file_completed(FileDownloadCompletedEvent {
            model_id: "embed".to_string(),
            file_id: "file-1".to_string(),
            file_name: "model.safetensors".to_string(),
            file_size: 7,
            timestamp: Utc::now(),
        })
        .await;

    assert!(result.is_err());
    assert_eq!(
        statuses(&pool).await,
        ("downloading".to_string(), "downloading".to_string()),
        "neither the file nor the model may be marked completed without the record"
    );
}

#[tokio::test]
async fn a_failure_that_cannot_fail_the_model_leaves_its_file_unchanged() {
    let (saga, pool) = saga_with_downloading_file().await;
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_failed BEFORE UPDATE OF status ON models
         WHEN NEW.status = 'failed'
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(&pool)
    .await
    .unwrap();

    let result = saga
        .handle_file_failed(FileDownloadFailedEvent {
            model_id: "embed".to_string(),
            file_id: "file-1".to_string(),
            file_name: "model.safetensors".to_string(),
            error: "network".to_string(),
            timestamp: Utc::now(),
        })
        .await;

    assert!(result.is_err());
    assert_eq!(
        statuses(&pool).await,
        ("downloading".to_string(), "downloading".to_string())
    );
}

#[tokio::test]
async fn reconcile_from_database_recovers_missed_completed_download_sessions() {
    use tokio_util::sync::CancellationToken;

    let (saga, pool) = saga_with_downloading_file().await;
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO download_sessions
             (id, url, destination, state, bytes_downloaded, total_bytes, bytes_per_second,
              retry_count, max_retries, created_at, updated_at, model_id, model_file_name)
         VALUES ('sess-1', 'https://example.com', '/tmp/embed/model.safetensors', 'completed',
                 7, 7, 0.0, 0, 3, ?1, ?1, 'embed', 'model.safetensors')",
    )
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();

    saga.reconcile_from_database(&CancellationToken::new())
        .await;

    assert_eq!(
        statuses(&pool).await,
        ("completed".to_string(), "completed".to_string()),
        "lag reconciliation must promote missed completed sessions in SQLite"
    );
}
