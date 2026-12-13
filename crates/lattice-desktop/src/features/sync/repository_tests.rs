use super::*;

#[tokio::test]
async fn config_outbox_documents_and_conflicts_round_trip() {
    let db = setup_sync_test_database().await;
    let store = SqliteSyncStateStore::new(db);

    assert!(store.load_config().await.unwrap().is_none());

    let device_id = Uuid::new_v4();
    let config = SyncConfigRecord {
        server_url: "https://sync.lattice.test".to_string(),
        device_id,
        device_name: "Test Laptop".to_string(),
        key_salt_b64: "AAAAAAAAAAAAAAAAAAAAAA==".to_string(),
        registered_at: None,
        last_acked_seq: 0,
        server_high_watermark_seq: 0,
        last_synced_at: None,
        last_error: None,
    };
    store.save_config(&config).await.unwrap();

    let loaded = store.load_config().await.unwrap().expect("saved config");
    assert_eq!(loaded, config);

    store.mark_registered("2026-12-13T00:00:00Z").await.unwrap();
    store
        .update_sync_progress(12, 15, Some("2026-12-13T00:01:00Z"), None)
        .await
        .unwrap();
    let updated = store.load_config().await.unwrap().unwrap();
    assert_eq!(
        updated.registered_at.as_deref(),
        Some("2026-12-13T00:00:00Z")
    );
    assert_eq!(updated.last_acked_seq, 12);
    assert_eq!(updated.server_high_watermark_seq, 15);

    // Outbox CRUD
    let op = store
        .enqueue_outbox(&NewOutboxOp {
            client_op_id: Uuid::new_v4(),
            action: SyncAction::Create,
            path: "notes/n1".to_string(),
            title: Some("Note 1".to_string()),
            content: Some("Hello world".to_string()),
            base_version: Some(0),
        })
        .await
        .unwrap();
    assert_eq!(store.count_outbox().await.unwrap(), 1);
    let listed = store.list_outbox(10).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, op.id);

    store.delete_outbox_ids(&[op.id]).await.unwrap();
    assert_eq!(store.count_outbox().await.unwrap(), 0);

    // Documents CRUD
    let doc = SyncDocumentRecord {
        path: "notes/n1".to_string(),
        title: Some("Note 1".to_string()),
        content: Some("Hello world".to_string()),
        content_hash: Some(workspace_note_digest("Note 1", "Hello world")),
        version: 1,
        deleted: false,
        updated_at: "2026-12-13T00:01:00Z".to_string(),
    };
    store.upsert_document(&doc).await.unwrap();
    assert_eq!(store.get_document("notes/n1").await.unwrap(), Some(doc));
    assert_eq!(store.count_synced_documents().await.unwrap(), 1);

    // Conflicts CRUD
    let conflict = SyncConflictRecord {
        id: 77,
        path: "notes/n1".to_string(),
        server_version: Some(3),
        incoming_base_version: Some(1),
        status: ConflictStatus::Pending,
        local_title: Some("Local Title".to_string()),
        local_content: Some("Local Body".to_string()),
        remote_title: Some("Remote Title".to_string()),
        remote_content: Some("Remote Body".to_string()),
        created_at: "2026-12-13T00:02:00Z".to_string(),
        resolved_at: None,
    };
    store.upsert_conflict(&conflict).await.unwrap();
    assert_eq!(store.count_pending_conflicts().await.unwrap(), 1);
    assert_eq!(store.list_conflicts(false).await.unwrap().len(), 1);

    store
        .mark_conflict_resolved(77, ConflictStatus::ResolvedLocal, "2026-12-13T00:03:00Z")
        .await
        .unwrap();
    assert_eq!(store.count_pending_conflicts().await.unwrap(), 0);
    assert_eq!(store.list_conflicts(false).await.unwrap().len(), 0);
    assert_eq!(store.list_conflicts(true).await.unwrap().len(), 1);

    // Clear all wipes everything cleanly
    store.clear_all().await.unwrap();
    assert!(store.load_config().await.unwrap().is_none());
    assert_eq!(store.count_synced_documents().await.unwrap(), 0);
    assert_eq!(store.list_conflicts(true).await.unwrap().len(), 0);
}

#[tokio::test]
async fn workspace_note_bridge_captures_and_applies_changes() {
    let db = setup_sync_test_database().await;
    let store = SqliteSyncStateStore::new(db);

    // Apply a remote create into daily_notes_workspace
    store
        .apply_workspace_note_change(
            "notes/alpha",
            SyncAction::Create,
            Some("Alpha"),
            Some("Initial body"),
        )
        .await
        .unwrap();

    // Capture detects the note as a new outbox op (since sync_documents has no row yet)
    let captured = store.capture_workspace_note_changes().await.unwrap();
    assert_eq!(captured, 1);

    // Calling capture again without mutations does not duplicate the pending outbox op
    let captured_again = store.capture_workspace_note_changes().await.unwrap();
    assert_eq!(captured_again, 0);

    // Mark synced & clear outbox
    store.delete_outbox_for_path("notes/alpha").await.unwrap();
    store
        .upsert_document(&SyncDocumentRecord {
            path: "notes/alpha".to_string(),
            title: Some("Alpha".to_string()),
            content: Some("Initial body".to_string()),
            content_hash: Some(workspace_note_digest("Alpha", "Initial body")),
            version: 1,
            deleted: false,
            updated_at: "2026-12-13T00:00:00Z".to_string(),
        })
        .await
        .unwrap();

    // No change -> 0 ops
    assert_eq!(store.capture_workspace_note_changes().await.unwrap(), 0);

    // Delete workspace note -> capture enqueues a Delete op
    store
        .apply_workspace_note_change("notes/alpha", SyncAction::Delete, None, None)
        .await
        .unwrap();
    assert_eq!(store.capture_workspace_note_changes().await.unwrap(), 1);
    let ops = store.list_outbox(10).await.unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].action, SyncAction::Delete);
    assert_eq!(ops[0].base_version, Some(1));
}
