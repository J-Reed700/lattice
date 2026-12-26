//! Bulk actions over more memories than one transaction takes.
use super::*;
use lattice_core::domain::memory_catalog::MEMORY_BULK_TX_BATCH_SIZE;

#[tokio::test]
async fn a_bulk_action_that_stops_half_way_says_what_it_saved() {
    let (db, pool) = setup().await;
    insert_chat(&pool, "chat", "space_general").await;
    let ids: Vec<String> = (0..=MEMORY_BULK_TX_BATCH_SIZE)
        .map(|index| format!("memory_{index}"))
        .collect();
    for id in &ids {
        insert_chat_memory(&pool, id, "chat", "preference").await;
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (last, first_batch) = ids.split_last().unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER broken BEFORE UPDATE OF state ON conversation_memory_items \
         WHEN OLD.id = '{last}' BEGIN SELECT RAISE(ABORT, 'disk is full'); END"
    )))
    .execute(&pool)
    .await
    .unwrap();

    let hub = RecordingHub::default();
    let result = bulk(&db, &hub, "forget", &ids).await;

    assert_eq!(result.updated_count as usize, first_batch.len());
    assert!(result.failure.unwrap().contains("disk is full"));
    assert_eq!(
        hub.take().len(),
        first_batch.len(),
        "the Hub hears of what was saved"
    );
    assert!(!item(&db, last).await.forgotten);

    // Nothing was saved, so there is only the error to report.
    let refused = commands::memory_bulk_command_impl(
        &db,
        &hub,
        MemoryBulkCommandRequestDto {
            action: "forget".into(),
            memory_ids: vec![(*last).to_owned()],
            scope: None,
            space_id: None,
        },
    )
    .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_bulk_action_partial_failure_sanitizes_database_schema_details() {
    let (db, pool) = setup().await;
    insert_chat(&pool, "chat", "space_general").await;
    let ids: Vec<String> = (0..=MEMORY_BULK_TX_BATCH_SIZE)
        .map(|index| format!("memory_{index}"))
        .collect();
    for id in &ids {
        insert_chat_memory(&pool, id, "chat", "preference").await;
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (last, first_batch) = ids.split_last().unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER broken_schema BEFORE UPDATE OF state ON conversation_memory_items \
         WHEN OLD.id = '{last}' \
         BEGIN SELECT RAISE(ABORT, 'no such table: conversation_memory_items'); END"
    )))
    .execute(&pool)
    .await
    .unwrap();

    let hub = RecordingHub::default();
    let result = bulk(&db, &hub, "forget", &ids).await;

    assert_eq!(result.updated_count as usize, first_batch.len());
    let failure = result.failure.expect("expected sanitized partial failure");
    assert!(failure.starts_with("Database error"));
    assert!(
        !failure.contains("conversation_memory_items"),
        "schema detail leaked: {failure}"
    );
}
