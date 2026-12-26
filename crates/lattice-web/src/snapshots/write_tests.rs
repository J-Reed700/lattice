//! The library conversation is filed into a space that still exists once the
//! write lock is the writer's own.
use super::gc::WebSnapshotGc;
use super::repository::SnapshotRepository;
use super::store::{new_id, SnapshotStore};
use lattice_core::shared::fs::SweepGate;
use lattice_core::shared::persistence::Database;
use lattice_store::file_intents::FileIntents;
use sqlx::sqlite::SqlitePoolOptions;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn the_library_conversation_follows_a_space_replaced_meanwhile() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("snapshots.db");
    lattice_core::shared::testing::sqlite::write_migrated(&path)
        .await
        .unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(lattice_core::shared::testing::sqlite::file_options(&path))
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    sqlx::query("INSERT INTO conversation_spaces (id, name) VALUES ('space_other', 'Other')")
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("DELETE FROM conversation_spaces WHERE id = 'space_general'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let other = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.commit().await.unwrap();
    });

    let id = SnapshotRepository::new(db)
        .library_conversation()
        .await
        .unwrap();

    other.await.unwrap();
    let space: String = sqlx::query_scalar("SELECT space_id FROM conversations WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(space, "space_other");
}

#[tokio::test]
async fn sweep_does_not_delete_a_failed_snapshot_that_was_retried_concurrently() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("snapshots.db");
    lattice_core::shared::testing::sqlite::write_migrated(&path)
        .await
        .unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(lattice_core::shared::testing::sqlite::file_options(&path))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv-gc', 'GC', 'space_general', '2026-10-13T00:00:00Z', '2026-10-13T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let retried_id = new_id();
    let failed_id = new_id();
    for (id, url) in [
        (&retried_id, "https://example.org/retried"),
        (&failed_id, "https://example.org/failed"),
    ] {
        sqlx::query(
            "INSERT INTO web_page_snapshots \
                 (id, conversation_id, normalized_url, requested_url, status, created_at) \
             VALUES (?, 'conv-gc', ?, ?, 'failed', '2026-10-13T00:00:00Z')",
        )
        .bind(id)
        .bind(url)
        .bind(url)
        .execute(&pool)
        .await
        .unwrap();
    }

    let root = directory.path().join("web-snapshots");
    let store = SnapshotStore::new(root.clone());
    store
        .write(&retried_id, b"old failed html".to_vec())
        .await
        .unwrap();
    store
        .write(&failed_id, b"stale failed html".to_vec())
        .await
        .unwrap();

    // Hold SQLite's write lock while simulating a concurrent retry of `retried_id`.
    // `gc.sweep()` reads `(live, failed)` via WAL `begin_read()`, sees both rows
    // as `failed`, then blocks on `begin_write()` before unlinking. Meanwhile the
    // retry writes the fresh HTML and flips `retried_id` to `ready`.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE web_page_snapshots SET status = 'ready' WHERE id = ?")
        .bind(&retried_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let retry_store = store.clone();
    let retry_id_clone = retried_id.clone();
    let retry_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        retry_store
            .write(&retry_id_clone, b"live retried html".to_vec())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    });

    let db = Database::new(pool.clone());
    let gate = Arc::new(SweepGate::default());
    gate.open();
    let gc = WebSnapshotGc::new(
        store.clone(),
        SnapshotRepository::new(db.clone()),
        FileIntents::new(db),
        gate,
    );

    let report = gc.sweep().await.unwrap();
    retry_task.await.unwrap();

    assert_eq!(report.removed_orphans, 1);
    assert_eq!(report.retained, 1);
    let retried_path = store.path_for(&retried_id).unwrap();
    let failed_path = store.path_for(&failed_id).unwrap();
    assert_eq!(
        std::fs::read_to_string(&retried_path).unwrap(),
        "live retried html"
    );
    assert!(!failed_path.exists());
}
