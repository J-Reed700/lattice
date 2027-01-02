//! Real PostgreSQL contract tests. Each test gets an isolated sqlx test database.
//! Run with DATABASE_URL set and `cargo test --test sync_persistence -- --ignored`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]
use std::sync::Arc;
use std::time::Duration;

use sourcework_sync::{
    error::AppError,
    persistence::{
        db::Database, listener::spawn_pg_notify_bridge, sync_repository::PgSyncRepository,
    },
    sync::{
        crypto::sha256_hex,
        events::{PG_NOTIFY_CHANNEL, PgNotifyEnvelope, RecvOutcome, SyncEventHub, SyncHubEvent},
        repository::{DeviceCredentialRegistration, ResolveConflictParams, SyncRepository},
        types::{ConflictResolution, E2eeEnvelope, PushChange, SyncAction},
    },
};
use sqlx::{PgPool, postgres::PgListener};
use uuid::Uuid;

fn change(path: &str) -> PushChange {
    PushChange {
        client_op_id: Uuid::now_v7(),
        action: SyncAction::Create,
        path: path.into(),
        title: Some("Title".into()),
        content: Some("content".into()),
        content_hash: None,
        base_version: Some(0),
        envelope: None,
    }
}

fn e2ee_change(path: &str, ciphertext: &[u8]) -> PushChange {
    let chunk_ref = sha256_hex(ciphertext);
    PushChange {
        client_op_id: Uuid::now_v7(),
        action: SyncAction::Create,
        path: path.into(),
        title: None,
        content: None,
        content_hash: Some(sha256_hex(ciphertext)),
        base_version: Some(0),
        envelope: Some(E2eeEnvelope {
            ciphertext: ciphertext.to_vec(),
            nonce: vec![0x42; 24],
            key_epoch: 1,
            aad_version: 1,
            chunk_refs: Some(vec![chunk_ref]),
        }),
    }
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn conflict_replay_uses_its_identity_index(pool: PgPool) {
    sqlx::query(
        "INSERT INTO conflicts (user_id,path)
         SELECT 42,'note-' || n || '.md' FROM generate_series(1,10000) n",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE conflicts")
        .execute(&pool)
        .await
        .unwrap();
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id,path,server_version,incoming_base_version,status,created_at,resolved_at
         FROM conflicts WHERE user_id=$1 AND server_op_seq=$2
           AND incoming_device_id=$3 AND incoming_client_op_id=$4",
    )
    .bind(42_i64)
    .bind(1_i64)
    .bind(1_i64)
    .bind(Uuid::nil())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("idx_conflicts_replay")),
        "{plan:?}"
    );
}

async fn device(repo: &PgSyncRepository, user: i64) -> Uuid {
    let id = Uuid::now_v7();
    repo.upsert_device(user, id, "test".into()).await.unwrap();
    id
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn pull_cursors_skip_own_history_without_skipping_another_devices_page(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool));
    let first = device(&repo, 42).await;
    let second = device(&repo, 42).await;
    let outsider = device(&repo, 43).await;
    repo.push_changes(42, first, vec![change("first.md")])
        .await
        .unwrap();
    repo.push_changes(42, second, vec![change("second.md"), change("third.md")])
        .await
        .unwrap();
    let latest = repo
        .push_changes(42, first, vec![change("fourth.md")])
        .await
        .unwrap();
    repo.push_changes(43, outsider, vec![change("private.md")])
        .await
        .unwrap();
    let page = repo.pull_changes(42, first, 0, 1).await.unwrap();
    assert_eq!(page.changes.len(), 1);
    assert_eq!(page.changes[0].path, "second.md");
    assert_eq!(page.next_seq, page.changes[0].seq);
    assert!(page.next_seq < latest.high_watermark_seq);
    let last = repo
        .pull_changes(42, first, page.next_seq, 2)
        .await
        .unwrap();
    assert_eq!(last.changes.len(), 1);
    assert_eq!(last.changes[0].path, "third.md");
    assert_eq!(last.next_seq, latest.high_watermark_seq);
    let idle = repo
        .pull_changes(42, first, last.next_seq, 2)
        .await
        .unwrap();
    assert!(idle.changes.is_empty());
    assert_eq!(idle.next_seq, last.next_seq);
    let own_only = repo.pull_changes(43, outsider, 0, 1).await.unwrap();
    assert!(own_only.changes.is_empty());
    assert!(own_only.next_seq > last.next_seq);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn retry_is_idempotent_and_pull_is_tenant_scoped(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let reader = device(&repo, 42).await;
    let outsider = device(&repo, 43).await;
    let op = change("note.md");
    let first = repo
        .push_changes(42, writer, vec![op.clone()])
        .await
        .unwrap();
    let retry = repo.push_changes(42, writer, vec![op]).await.unwrap();
    assert_eq!(retry.high_watermark_seq, first.high_watermark_seq);
    assert_eq!(retry.newly_applied_count, 0);
    assert_eq!(
        repo.pull_changes(42, reader, 0, 100)
            .await
            .unwrap()
            .changes
            .len(),
        1
    );
    assert!(
        repo.pull_changes(43, outsider, 0, 100)
            .await
            .unwrap()
            .changes
            .is_empty()
    );
    assert!(matches!(
        repo.get_device(43, writer).await,
        Err(AppError::NotFound(_))
    ));
    let version: i64 = sqlx::query_scalar(
        "SELECT version FROM document_heads WHERE user_id=42 AND path='note.md'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(version, 1);

    // Verify op_id uses UUIDv7 and user_sync_sequences matches high_watermark_seq.
    let stored_op_id: Uuid =
        sqlx::query_scalar("SELECT op_id FROM document_ops WHERE user_id=42 LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored_op_id.get_version_num(), 7);
    let seq_counter: i64 =
        sqlx::query_scalar("SELECT next_seq FROM user_sync_sequences WHERE user_id=42")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seq_counter, first.high_watermark_seq);

    assert_eq!(
        repo.ack_checkpoint(42, reader, first.high_watermark_seq)
            .await
            .unwrap()
            .last_acked_seq,
        first.high_watermark_seq
    );
    assert_eq!(
        repo.ack_checkpoint(42, reader, 0)
            .await
            .unwrap()
            .last_acked_seq,
        first.high_watermark_seq
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn failed_batch_rolls_back_operations_heads_and_sequence_counter(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let valid = change("valid.md");
    let mut invalid = change("invalid.md");
    invalid.content_hash = Some("x".repeat(65));
    assert!(
        repo.push_changes(42, writer, vec![valid.clone(), invalid])
            .await
            .is_err()
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_ops")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_heads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let seq_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_sync_sequences")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(seq_rows, 0);
    assert_eq!(
        repo.push_changes(42, writer, vec![valid])
            .await
            .unwrap()
            .accepted_paths,
        vec!["valid.md"]
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn concurrent_first_writes_preserve_optimistic_conflict_detection(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let first_device = device(&repo, 42).await;
    let second_device = device(&repo, 42).await;
    // Widen the empty-head race; row locks alone cannot lock a row that is absent.
    sqlx::raw_sql("CREATE FUNCTION slow_head_insert() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.1); RETURN NEW; END $$;
        CREATE TRIGGER slow_head BEFORE INSERT ON document_heads FOR EACH ROW EXECUTE FUNCTION slow_head_insert();")
        .execute(&pool).await.unwrap();
    let (a, b) = tokio::join!(
        repo.push_changes(42, first_device, vec![change("same.md")]),
        repo.push_changes(42, second_device, vec![change("same.md")])
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.accepted_paths.len() + b.accepted_paths.len(), 1);
    assert_eq!(a.conflicts.len() + b.conflicts.len(), 1);
    let version: i64 =
        sqlx::query_scalar("SELECT version FROM document_heads WHERE path='same.md'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(version, 1);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn retry_preserves_conflict_after_head_advances(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    repo.push_changes(42, writer, vec![change("note.md")])
        .await
        .unwrap();
    let stale = change("note.md");
    let first = repo
        .push_changes(42, writer, vec![stale.clone()])
        .await
        .unwrap();
    assert!(first.accepted_paths.is_empty());
    assert_eq!(first.conflicts.len(), 1);
    let mut update = change("note.md");
    update.action = SyncAction::Update;
    update.base_version = Some(1);
    let latest = repo.push_changes(42, writer, vec![update]).await.unwrap();
    let replay = repo.push_changes(42, writer, vec![stale]).await.unwrap();
    assert!(replay.accepted_paths.is_empty());
    assert_eq!(replay.conflicts.len(), 1);
    assert_eq!(replay.conflicts[0].id, first.conflicts[0].id);
    assert_eq!(replay.conflicts[0].server_version, Some(1));
    assert_eq!(replay.high_watermark_seq, latest.high_watermark_seq);
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_ops), (SELECT count(*) FROM conflicts), (SELECT count(*) FROM outbox)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (3, 1, 2));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn reused_operation_id_rejects_changed_payload_and_rolls_back_batch(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let original = change("note.md");
    repo.push_changes(42, writer, vec![original.clone()])
        .await
        .unwrap();
    for field in 0..6 {
        let mut changed = original.clone();
        match field {
            0 => changed.action = SyncAction::Delete,
            1 => changed.path = "other.md".into(),
            2 => changed.title = None,
            3 => changed.content = Some("changed".into()),
            4 => changed.content_hash = Some("abc".into()),
            _ => changed.base_version = Some(1),
        }
        let result = repo
            .push_changes(42, writer, vec![change("rollback.md"), changed])
            .await;
        assert!(
            matches!(result, Err(AppError::Conflict(_))),
            "field {field}"
        );
    }
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_ops), (SELECT count(*) FROM document_heads), (SELECT count(*) FROM outbox)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn e2ee_envelopes_persist_across_push_pull_conflict_resolve_and_delete(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 55).await;
    let reader = device(&repo, 55).await;

    let initial = e2ee_change("opaque-doc-001", b"ciphertext-v1");
    repo.push_changes(55, writer, vec![initial.clone()])
        .await
        .unwrap();

    // Replaying the same client_op_id with tampered ciphertext must fail closed.
    let mut tampered = initial.clone();
    tampered.envelope.as_mut().unwrap().ciphertext = b"tampered-bytes".to_vec();
    assert!(matches!(
        repo.push_changes(55, writer, vec![tampered]).await,
        Err(AppError::Conflict(_))
    ));

    // Reader pulls the opaque E2EE envelope with zero plaintext columns.
    let pulled = repo.pull_changes(55, reader, 0, 50).await.unwrap();
    assert_eq!(pulled.changes.len(), 1);
    assert!(pulled.changes[0].title.is_none());
    assert!(pulled.changes[0].content.is_none());
    assert_eq!(
        pulled.changes[0].envelope.as_ref().unwrap().ciphertext,
        b"ciphertext-v1"
    );

    // Trigger conflict with a second E2EE write at stale base_version 0.
    let conflicting = e2ee_change("opaque-doc-001", b"ciphertext-branch");
    let pushed = repo
        .push_changes(55, writer, vec![conflicting])
        .await
        .unwrap();
    assert_eq!(pushed.conflicts.len(), 1);
    assert_eq!(
        pushed.conflicts[0].envelope.as_ref().unwrap().ciphertext,
        b"ciphertext-branch"
    );

    // Resolve via E2EE merge envelope with chunk_refs: None over a conflict that
    // had chunk_refs: Some(...) to verify stale chunk_refs are atomically cleared.
    let merged_env = E2eeEnvelope {
        ciphertext: b"ciphertext-merged-v2".to_vec(),
        nonce: vec![0x99; 24],
        key_epoch: 2,
        aad_version: 1,
        chunk_refs: None,
    };
    let committed_seq = repo
        .resolve_conflict_with_params(ResolveConflictParams {
            user_id: 55,
            device_id: writer,
            conflict_id: pushed.conflicts[0].id,
            resolution: ConflictResolution::ResolvedMerge,
            merged_content: None,
            merged_envelope: Some(merged_env.clone()),
            head_version: Some(1),
        })
        .await
        .unwrap();
    assert!(committed_seq.is_some());

    let conflict_chunk_refs: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT chunk_refs FROM conflicts WHERE id = $1")
            .bind(pushed.conflicts[0].id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        conflict_chunk_refs.is_none(),
        "merged E2EE envelope with chunk_refs: None must clear stale conflict chunk_refs"
    );

    let after_merge = repo
        .pull_changes(55, reader, pulled.next_seq, 50)
        .await
        .unwrap();
    assert_eq!(after_merge.changes.len(), 1);
    assert_eq!(after_merge.changes[0].envelope.as_ref(), Some(&merged_env));

    // Deleting the head clears both plaintext and E2EE envelope columns.
    let delete_op = PushChange {
        client_op_id: Uuid::now_v7(),
        action: SyncAction::Delete,
        path: "opaque-doc-001".into(),
        title: None,
        content: None,
        content_hash: None,
        base_version: Some(2),
        envelope: None,
    };
    repo.push_changes(55, writer, vec![delete_op])
        .await
        .unwrap();
    let stored_ct: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT ciphertext FROM document_heads WHERE user_id = 55 AND path = 'opaque-doc-001'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(stored_ct.is_none());
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn encrypted_chunks_are_content_addressed_idempotent_and_tenant_isolated(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool));
    let bytes = b"fastcdc-encrypted-chunk-bytes-0123456789".to_vec();
    let digest = sha256_hex(&bytes);

    let first = repo
        .put_encrypted_chunk(70, &digest, bytes.clone())
        .await
        .unwrap();
    assert!(first.created);
    assert_eq!(first.byte_len, bytes.len());

    let dup = repo
        .put_encrypted_chunk(70, &digest, bytes.clone())
        .await
        .unwrap();
    assert!(!dup.created);

    assert_eq!(
        repo.head_encrypted_chunk(70, &digest).await.unwrap(),
        Some(bytes.len())
    );
    assert_eq!(
        repo.get_encrypted_chunk(70, &digest)
            .await
            .unwrap()
            .unwrap()
            .ciphertext,
        bytes
    );

    // Another tenant cannot observe or read tenant 70's chunks.
    assert!(
        repo.head_encrypted_chunk(71, &digest)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.get_encrypted_chunk(71, &digest)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn sync_devices_authenticate_and_revoke_instantly(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let device_id = Uuid::now_v7();
    let token_hash = sha256_hex(b"per-device-bearer-token-high-entropy-0123456789");

    repo.upsert_device_with_auth(
        80,
        device_id,
        "Work Laptop".into(),
        Some(DeviceCredentialRegistration {
            token_hash: token_hash.clone(),
            public_key: Some("ed25519:pubkey-1".into()),
        }),
    )
    .await
    .unwrap();

    let found = repo
        .find_active_device_by_token_hash(&token_hash)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.user_id, 80);
    assert_eq!(found.device_id, device_id);
    assert!(found.revoked_at.is_none());

    // Throttled touch keeps fresh last_seen_at unchanged and updates stale rows.
    repo.touch_sync_device_last_seen(device_id).await.unwrap();
    let still_fresh = repo
        .find_active_device_by_token_hash(&token_hash)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still_fresh.last_seen_at, found.last_seen_at);

    sqlx::query(
        "UPDATE sync_devices SET last_seen_at = now() - interval '2 minutes' WHERE device_id = $1",
    )
    .bind(device_id)
    .execute(&pool)
    .await
    .unwrap();
    let stale_before = repo
        .find_active_device_by_token_hash(&token_hash)
        .await
        .unwrap()
        .unwrap();
    repo.touch_sync_device_last_seen(device_id).await.unwrap();
    let refreshed = repo
        .find_active_device_by_token_hash(&token_hash)
        .await
        .unwrap()
        .unwrap();
    assert!(refreshed.last_seen_at > stale_before.last_seen_at);

    // Cross-tenant revoke must fail with NotFound.
    assert!(matches!(
        repo.revoke_device(81, device_id).await,
        Err(AppError::NotFound(_))
    ));

    // Tenant revoke takes effect immediately.
    let revoked_at = repo.revoke_device(80, device_id).await.unwrap();
    assert!(
        repo.find_active_device_by_token_hash(&token_hash)
            .await
            .unwrap()
            .is_none()
    );
    // Repeated revoke is idempotent and keeps original timestamp.
    assert_eq!(repo.revoke_device(80, device_id).await.unwrap(), revoked_at);

    // Re-registering a revoked device fails closed.
    assert!(matches!(
        repo.upsert_device_with_auth(
            80,
            device_id,
            "Work Laptop".into(),
            Some(DeviceCredentialRegistration {
                token_hash: sha256_hex(b"new-token-for-revoked-device-0123456789"),
                public_key: None,
            }),
        )
        .await,
        Err(AppError::Conflict(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn pg_notify_emits_on_commit_and_bridges_cross_instance_hub(pool: PgPool) {
    let db = Database::from(pool.clone());
    let writer_instance = Uuid::now_v7();
    let repo = PgSyncRepository::new(db.clone()).with_instance_id(writer_instance);
    let writer = device(&repo, 91).await;

    // Attach a raw PgListener and a cross-instance SyncEventHub bridge.
    let mut raw_listener = PgListener::connect_with(&pool).await.unwrap();
    raw_listener.listen(PG_NOTIFY_CHANNEL).await.unwrap();

    let remote_hub = Arc::new(SyncEventHub::new());
    // Once it listens, the bridge ends the streams that were open before.
    let mut before_bridge = remote_hub.subscribe(91);
    let bridge = spawn_pg_notify_bridge(db, Arc::clone(&remote_hub));
    let ended = tokio::time::timeout(Duration::from_secs(3), before_bridge.recv())
        .await
        .unwrap();
    assert_eq!(ended, RecvOutcome::Closed);
    let mut hub_rx = remote_hub.subscribe(91);

    let pushed = repo
        .push_changes(91, writer, vec![change("notify-me.md")])
        .await
        .unwrap();

    let notification = tokio::time::timeout(Duration::from_secs(3), raw_listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notification.channel(), PG_NOTIFY_CHANNEL);
    let envelope: PgNotifyEnvelope = serde_json::from_str(notification.payload()).unwrap();
    assert_eq!(envelope.origin_instance_id, writer_instance);
    let SyncHubEvent::Delta(delta) = envelope.event else {
        panic!("expected delta notify event");
    };
    assert_eq!(delta.user_id, 91);
    assert_eq!(delta.high_watermark_seq, pushed.high_watermark_seq);

    let bridged = tokio::time::timeout(Duration::from_secs(3), hub_rx.recv())
        .await
        .unwrap();
    let RecvOutcome::Event(SyncHubEvent::Delta(bridged_delta)) = bridged else {
        panic!("expected bridged delta event");
    };
    assert_eq!(bridged_delta.user_id, 91);
    assert_eq!(bridged_delta.high_watermark_seq, pushed.high_watermark_seq);

    // Revoking a device emits a cross-instance DeviceRevoked notification too.
    let revoked_device = Uuid::now_v7();
    repo.upsert_device_with_auth(
        91,
        revoked_device,
        "Revokable".into(),
        Some(DeviceCredentialRegistration {
            token_hash: sha256_hex(b"notify-revoke-test-token-with-enough-entropy-012345"),
            public_key: None,
        }),
    )
    .await
    .unwrap();
    repo.revoke_device(91, revoked_device).await.unwrap();
    let revoke_event = tokio::time::timeout(Duration::from_secs(3), hub_rx.recv())
        .await
        .unwrap();
    assert_eq!(
        revoke_event,
        RecvOutcome::Event(SyncHubEvent::DeviceRevoked {
            user_id: 91,
            device_id: revoked_device,
        })
    );

    bridge.abort();
}
