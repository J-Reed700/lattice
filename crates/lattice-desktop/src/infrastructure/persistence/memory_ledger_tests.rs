use super::{
    correct_memory_tx, forget_memory_tx, reactivate_memory_tx, remember_memory_tx, set_dates_tx,
    verify_memory_tx, CorrectParams, ReactivateParams, RememberParams,
    MEMORY_POOL_SHARED_KINDS_SQL,
};
use lattice_core::domain::conversation::memory::SHARED_POOL_MEMORY_KINDS;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use sqlx::SqlitePool;

#[test]
fn shared_kinds_sql_matches_domain_constant() {
    let expected = SHARED_POOL_MEMORY_KINDS
        .iter()
        .map(|kind| format!("'{kind}'"))
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(MEMORY_POOL_SHARED_KINDS_SQL, expected);
}

async fn setup_plain_space_chat() -> (Database, SqlitePool, String) {
    let pool = migrated_in_memory().await.unwrap();
    let db = Database::new(pool.clone());
    let conv_id = "conv_ledger_test".to_owned();
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Plain Space Chat', 'space_general', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(&conv_id)
    .execute(&pool)
    .await
    .unwrap();
    (db, pool, conv_id)
}

#[tokio::test]
async fn reactivate_memory_tx_clears_tombstone_for_null_scoped_plain_space_chat_item() {
    let (db, pool, conv_id) = setup_plain_space_chat().await;
    let now = "2026-12-10T10:00:00Z";

    // Remember a shared-kind item with NULL scope_kind in a plain space chat.
    let mut tx = db.begin_write().await.unwrap();
    let item_id = remember_memory_tx(
        &mut tx,
        RememberParams {
            conv_id: &conv_id,
            text: "Prefers dark mode",
            kind: "preference",
            scope_kind: None,
            scope_key: None,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now,
            operation: "test_remember",
            event_operation_id: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Forgetting records a space tombstone for `space_general`.
    let mut tx = db.begin_write().await.unwrap();
    forget_memory_tx(
        &mut tx,
        &item_id,
        &[&conv_id],
        "2026-12-10T11:00:00Z",
        "test_forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let tb_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hub_memory_tombstones \
         WHERE item_id = ? AND scope_kind = 'space' AND scope_key = 'space_general'",
    )
    .bind(&item_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tb_count, 1);

    // Seed an unrelated tombstone for a different space; it must remain intact.
    sqlx::query(
        "INSERT INTO hub_memory_tombstones \
            (item_id, scope_kind, scope_key, source_space_id, tombstoned_at) \
         VALUES (?, 'space', 'other_space', 'other_space', '2026-12-10T11:00:00Z')",
    )
    .bind(&item_id)
    .execute(&pool)
    .await
    .unwrap();

    // Reactivating with scope_kind: None in the plain space chat must clear the
    // `space_general` tombstone without touching `other_space`.
    let mut tx = db.begin_write().await.unwrap();
    reactivate_memory_tx(
        &mut tx,
        ReactivateParams {
            item_id: &item_id,
            conv_id: &conv_id,
            new_statement: None,
            scope_kind: None,
            scope_key: None,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            preserve_existing_verified_at: true,
            now: "2026-12-10T12:00:00Z",
            operation: "test_reactivate",
            event_operation_id: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let general_tb: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hub_memory_tombstones \
         WHERE item_id = ? AND scope_kind = 'space' AND scope_key = 'space_general'",
    )
    .bind(&item_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        general_tb, 0,
        "stale space_general tombstone must be cleared"
    );

    let other_tb: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hub_memory_tombstones \
         WHERE item_id = ? AND scope_kind = 'space' AND scope_key = 'other_space'",
    )
    .bind(&item_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(other_tb, 1, "unrelated space tombstone must remain intact");
}

#[tokio::test]
async fn verify_and_set_dates_return_not_found_for_missing_item() {
    let (db, pool, conv_id) = setup_plain_space_chat().await;
    let now = "2026-12-10T10:00:00Z";

    let mut tx = db.begin_write().await.unwrap();
    let verify_err = verify_memory_tx(
        &mut tx,
        "missing-item-id",
        &[&conv_id],
        now,
        "test_verify",
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(verify_err, AppError::NotFound(_)));
    drop(tx);

    let mut tx = db.begin_write().await.unwrap();
    let dates_err = set_dates_tx(
        &mut tx,
        "missing-item-id",
        Some("2026-12-01T00:00:00Z"),
        Some("2027-01-01T00:00:00Z"),
        &[&conv_id],
        now,
        "test_set_dates",
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(dates_err, AppError::NotFound(_)));
    drop(tx);

    let event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_events WHERE conversation_id = ?",
    )
    .bind(&conv_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event_count, 0, "NotFound mutations must not emit events");

    // Existing item succeeds for both verify and set_dates.
    let mut tx = db.begin_write().await.unwrap();
    let item_id = remember_memory_tx(
        &mut tx,
        RememberParams {
            conv_id: &conv_id,
            text: "Release deadline is Friday",
            kind: "goal",
            scope_kind: Some("personal"),
            scope_key: None,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now,
            operation: "test_remember",
            event_operation_id: None,
        },
    )
    .await
    .unwrap();
    verify_memory_tx(&mut tx, &item_id, &[&conv_id], now, "test_verify", None)
        .await
        .unwrap();
    set_dates_tx(
        &mut tx,
        &item_id,
        Some("2026-12-01T00:00:00Z"),
        Some("2027-01-01T00:00:00Z"),
        &[&conv_id],
        now,
        "test_set_dates",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn correct_memory_tx_is_idempotent_on_event_operation_id() {
    let (db, pool, conv_id) = setup_plain_space_chat().await;
    let now = "2026-12-10T10:00:00Z";

    let mut tx = db.begin_write().await.unwrap();
    let orig_id = remember_memory_tx(
        &mut tx,
        RememberParams {
            conv_id: &conv_id,
            text: "Deploy on Tuesdays",
            kind: "decision",
            scope_kind: Some("personal"),
            scope_key: None,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now,
            operation: "test_remember",
            event_operation_id: Some("op-remember-1"),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut tx = db.begin_write().await.unwrap();
    let first_new_id = correct_memory_tx(
        &mut tx,
        CorrectParams {
            write_conv_id: &conv_id,
            target_id: &orig_id,
            target_owner_conv_id: &conv_id,
            text: "Deploy on Thursdays",
            scope_kind: None,
            scope_key: None,
            keep_target_scope_if_none: true,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now: "2026-12-10T11:00:00Z",
            operation: "test_correct",
            event_operation_id: Some("op-correct-1"),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_ne!(first_new_id, orig_id);

    // Replaying the same operation_id returns the already-created correction ID
    // cleanly without failing NotFound or inserting duplicate items/messages.
    let mut tx = db.begin_write().await.unwrap();
    let replay_new_id = correct_memory_tx(
        &mut tx,
        CorrectParams {
            write_conv_id: &conv_id,
            target_id: &orig_id,
            target_owner_conv_id: &conv_id,
            text: "Deploy on Thursdays",
            scope_kind: None,
            scope_key: None,
            keep_target_scope_if_none: true,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now: "2026-12-10T11:05:00Z",
            operation: "test_correct",
            event_operation_id: Some("op-correct-1"),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(replay_new_id, first_new_id);

    let item_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_items WHERE conversation_id = ?",
    )
    .bind(&conv_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(item_count, 2);

    let msg_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?")
            .bind(&conv_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(msg_count, 2);
}
