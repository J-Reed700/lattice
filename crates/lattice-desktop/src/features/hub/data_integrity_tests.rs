//! Targeted unit tests for Memory Hub data integrity, sync_seq triggers,
//! cross-path idempotency, pull-sync resilience, retention sweeps, and schema
//! hygiene (`20261226000000_memory_hub_sync_and_fk_indexes.sql`).

use crate::features::hub::repository::{
    audit_store, ledger_apply, memory_sync_repo, proposal_store, pull_sync_memory, pull_sync_store,
};
use crate::features::hub::scope::encode_sync_seq_cursor;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    AcceptedChange, AuditEntry, AuditOutcome, Capability, CapabilitySet, ClientId, FactKind,
    FactScope, Grant, GrantableSensitivity, HubError, InstanceId, MemorySyncQuery, OperationId,
    Principal, Proposal, ProposalId, ProposalPayload, ProposalState, Provenance, Trust, Validity,
    VaultId, VaultSelector,
};
use lattice_hub::policy::{Policy, Recall};
use sqlx::SqlitePool;

async fn test_db() -> (Database, SqlitePool) {
    let pool = migrated_in_memory().await.unwrap();
    (Database::new(pool.clone()), pool)
}

async fn insert_space(pool: &SqlitePool, id: &str, name: &str, sensitivity: &str) {
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(name)
    .bind(sensitivity)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_client(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO hub_clients (id, name, token_digest, created_at) \
         VALUES (?, 'test-client', ?, '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(vec![0xABu8; 32])
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn deleting_restricted_space_bumps_document_and_scope_sync_seq() {
    let (_db, pool) = test_db().await;
    insert_space(&pool, "space_pub", "Public", "public").await;
    insert_space(&pool, "space_res", "Restricted", "restricted").await;

    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, source_type) \
         VALUES ('doc_multi', '/tmp/doc.md', 'doc.md', 10, '2026-12-01T00:00:00Z', 'chk1', 'local')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for space in ["space_pub", "space_res"] {
        sqlx::query(
            "INSERT INTO document_space_memberships (document_id, space_id, created_at) \
             VALUES ('doc_multi', ?, '2026-12-01T00:00:00Z')",
        )
        .bind(space)
        .execute(&pool)
        .await
        .unwrap();
    }

    let before_scope: i64 = sqlx::query_scalar("SELECT sync_seq FROM hub_scope_state WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let before_doc: i64 =
        sqlx::query_scalar("SELECT sync_seq FROM documents WHERE id = 'doc_multi'")
            .fetch_one(&pool)
            .await
            .unwrap();

    sqlx::query("DELETE FROM conversation_spaces WHERE id = 'space_res'")
        .execute(&pool)
        .await
        .unwrap();

    let after_scope: i64 = sqlx::query_scalar("SELECT sync_seq FROM hub_scope_state WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let after_doc: i64 =
        sqlx::query_scalar("SELECT sync_seq FROM documents WHERE id = 'doc_multi'")
            .fetch_one(&pool)
            .await
            .unwrap();

    assert!(after_scope > before_scope);
    assert!(after_doc > before_doc);
    assert_eq!(after_doc, after_scope);
}

#[tokio::test]
async fn migration_indexes_hot_fks_and_drops_web_assets() {
    let (_db, pool) = test_db().await;
    let web_assets_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'web_assets'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(web_assets_exists, 0);

    for idx in [
        "idx_conversation_memory_items_superseded_by",
        "idx_learning_lesson_reviews_job_id",
        "idx_conversations_lesson_id",
        "idx_explorer_folders_last_thread_id",
        "idx_explorer_folders_space_id",
        "idx_custom_collections_parent_id",
        "idx_content_edits_reverts_edit_id",
        "idx_tutor_card_askings_card_id",
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?",
        )
        .bind(idx)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "expected FK index {idx} to exist");
    }
}

#[tokio::test]
async fn cross_path_idempotency_rejects_mismatched_replays_and_cross_path_duplicates() {
    let (db, pool) = test_db().await;
    insert_space(&pool, "space_work", "Work", "public").await;
    insert_client(&pool, "client_a").await;

    let client_id = ClientId::new("client_a").unwrap();
    let instance_id = InstanceId::new("hub_inst").unwrap();
    let op_queued = OperationId::new("op_queued_1").unwrap();
    let now = Utc::now();

    let proposal = Proposal {
        id: ProposalId::new("prop_1").unwrap(),
        client_id: client_id.clone(),
        operation_id: op_queued.clone(),
        payload: ProposalPayload::Remember {
            statement: "Rust 2024 edition".to_owned(),
            kind: FactKind::Decision,
            scope: FactScope::Space(VaultId::new("space_work").unwrap()),
            validity: Validity::default(),
            evidence: Vec::new(),
        },
        provenance: Provenance {
            instance: instance_id.clone(),
            client: Some(client_id.clone()),
            trust: Trust::Client,
            observed_at: now,
        },
        evidence_trust: Trust::Untrusted,
        state: ProposalState::Pending,
        created_at: now,
        decided_at: None,
    };

    let first = proposal_store::enqueue_proposal(&db, &proposal)
        .await
        .unwrap();
    assert!(!first.already_existed);

    // Same payload replay succeeds idempotently.
    let replay = proposal_store::enqueue_proposal(&db, &proposal)
        .await
        .unwrap();
    assert!(replay.already_existed);
    assert_eq!(replay.proposal_id, first.proposal_id);

    // Mismatched payload with same (client_id, operation_id) is rejected.
    let mut mutated = proposal.clone();
    mutated.id = ProposalId::new("prop_2").unwrap();
    mutated.payload = ProposalPayload::Remember {
        statement: "Different statement".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(VaultId::new("space_work").unwrap()),
        validity: Validity::default(),
        evidence: Vec::new(),
    };
    assert!(matches!(
        proposal_store::enqueue_proposal(&db, &mutated).await,
        Err(HubError::InvalidQuery(_))
    ));

    // Attempting auto-apply with the queued operation_id is blocked.
    let change_same_op = AcceptedChange {
        client_id: client_id.clone(),
        operation_id: op_queued.clone(),
        statement: "Rust 2024 edition".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(VaultId::new("space_work").unwrap()),
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: proposal.provenance.clone(),
    };
    assert!(matches!(
        proposal_store::apply_accepted_change(&db, &change_same_op, &instance_id).await,
        Err(HubError::InvalidQuery(_))
    ));

    // Accepting the proposal stamps `event_operation_id` into conversation_memory_events.
    let decision = proposal_store::accept_proposal(&db, "prop_1")
        .await
        .unwrap();
    assert!(!decision.already_decided);
    let event_op_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_events WHERE operation_id = 'hub:8:client_a:op_queued_1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event_op_count, 1);

    // Retrying `enqueue_proposal` with the exact same payload AFTER `accept_proposal`
    // must still succeed idempotently (even though `hub_memory_origins` now also has the op).
    let accepted_replay = proposal_store::enqueue_proposal(&db, &proposal)
        .await
        .unwrap();
    assert!(accepted_replay.already_existed);
    assert_eq!(accepted_replay.proposal_id, first.proposal_id);
    assert_eq!(accepted_replay.state, ProposalState::Accepted);

    // Auto-apply path: replay with same payload returns existing fact; mismatch or enqueue fails.
    let op_applied = OperationId::new("op_applied_1").unwrap();
    let change = AcceptedChange {
        client_id: client_id.clone(),
        operation_id: op_applied.clone(),
        statement: "Auto-accepted fact".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(VaultId::new("space_work").unwrap()),
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: proposal.provenance.clone(),
    };
    let applied = proposal_store::apply_accepted_change(&db, &change, &instance_id)
        .await
        .unwrap();
    let replayed = proposal_store::apply_accepted_change(&db, &change, &instance_id)
        .await
        .unwrap();
    assert_eq!(replayed.id, applied.id);

    let looked_up = ledger_apply::lookup_applied_memory_by_operation(
        &db,
        &client_id,
        &op_applied,
        &instance_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(looked_up.id, applied.id);

    let mut changed_payload = change.clone();
    changed_payload.statement = "Tampered statement".to_owned();
    assert!(matches!(
        proposal_store::apply_accepted_change(&db, &changed_payload, &instance_id).await,
        Err(HubError::InvalidQuery(_))
    ));

    let mut cross_enqueue = proposal;
    cross_enqueue.id = ProposalId::new("prop_3").unwrap();
    cross_enqueue.operation_id = op_applied;
    assert!(matches!(
        proposal_store::enqueue_proposal(&db, &cross_enqueue).await,
        Err(HubError::InvalidQuery(_))
    ));
}

#[tokio::test]
async fn pull_sync_degrades_bad_timestamps_and_bumps_memory_revision_on_metadata_update() {
    let (db, pool) = test_db().await;
    insert_space(&pool, "space_sync", "Sync", "public").await;

    let bad_entry = pull_sync_store::RemoteMemorySyncEntry {
        id: "rem_1".to_owned(),
        statement: "Project uses SQLite WAL".to_owned(),
        kind: "decision".to_owned(),
        scope_kind: "space".to_owned(),
        vault_id: Some("space_sync".to_owned()),
        status: "active".to_owned(),
        valid_from: Some("not-a-timestamp".to_owned()),
        valid_until: None,
        verified_at: Some("also-bad".to_owned()),
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:00Z".to_owned(),
        updated_at: "2026-12-01T00:00:00Z".to_owned(),
    };

    let counts = pull_sync_memory::reconcile_memory_page(
        &db,
        "hub_1",
        std::slice::from_ref(&bad_entry),
        Some("cur_1"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(counts.synced, 1);

    let local_id: String = sqlx::query_scalar(
        "SELECT local_memory_id FROM hub_pulled_memories WHERE remote_memory_id = 'rem_1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (conv_id, rev_before, updated_before): (String, i64, String) = sqlx::query_as(
        "SELECT conversation_id, revision, updated_at FROM conversation_memory_items WHERE id = ?",
    )
    .bind(&local_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mem_rev_before: i64 = sqlx::query_scalar(
        "SELECT memory_revision FROM conversation_memory_state WHERE conversation_id = ?",
    )
    .bind(&conv_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Metadata-only update (identical statement, updated verified_at + updated_at).
    let mut meta_update = bad_entry;
    meta_update.valid_from = None;
    meta_update.verified_at = Some("2026-12-02T12:00:00Z".to_owned());
    meta_update.updated_at = "2026-12-02T12:00:00Z".to_owned();

    pull_sync_memory::reconcile_memory_page(&db, "hub_1", &[meta_update], Some("cur_2"), true)
        .await
        .unwrap();

    let (rev_after, updated_after): (i64, String) =
        sqlx::query_as("SELECT revision, updated_at FROM conversation_memory_items WHERE id = ?")
            .bind(&local_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let mem_rev_after: i64 = sqlx::query_scalar(
        "SELECT memory_revision FROM conversation_memory_state WHERE conversation_id = ?",
    )
    .bind(&conv_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert!(rev_after > rev_before);
    assert!(mem_rev_after > mem_rev_before);
    assert!(updated_after >= updated_before);
}

#[tokio::test]
async fn retention_sweeps_prune_audit_and_tombstones_and_enforce_min_retained_sync_seq() {
    let (db, pool) = test_db().await;
    insert_space(&pool, "space_ret", "Retention", "public").await;

    let caller = ClientId::new("spoke_1").unwrap();
    let old_ts = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let new_ts = chrono::DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);

    audit_store::insert_audit_batch(
        &db,
        &[
            AuditEntry {
                at: old_ts,
                client_id: caller.clone(),
                operation: "recall".to_owned(),
                outcome: AuditOutcome::Ok,
                result_ids: Vec::new(),
                latency_ms: 5,
            },
            AuditEntry {
                at: new_ts,
                client_id: caller.clone(),
                operation: "recall".to_owned(),
                outcome: AuditOutcome::Ok,
                result_ids: Vec::new(),
                latency_ms: 5,
            },
        ],
    )
    .await
    .unwrap();
    let pruned_audit = audit_store::prune_audit_before(&db, "2026-06-01T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(pruned_audit, 1);

    sqlx::query(
        "INSERT INTO hub_memory_tombstones (item_id, scope_kind, scope_key, tombstoned_at) \
         VALUES ('tomb_old', 'space', 'space_ret', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let old_seq: i64 =
        sqlx::query_scalar("SELECT sync_seq FROM hub_memory_tombstones WHERE item_id = 'tomb_old'")
            .fetch_one(&pool)
            .await
            .unwrap();

    sqlx::query(
        "INSERT INTO hub_memory_tombstones (item_id, scope_kind, scope_key, tombstoned_at) \
         VALUES ('tomb_new', 'space', 'space_ret', '2026-12-20T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let pruned = memory_sync_repo::prune_memory_tombstones(&db, "2026-06-01T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(pruned.deleted, 1);
    assert_eq!(pruned.min_retained_sync_seq, old_seq + 1);

    let grant = Grant::builder()
        .read_vaults(VaultSelector::All)
        .read_ceiling(Some(GrantableSensitivity::PUBLIC))
        .capabilities(CapabilitySet::single(Capability::Recall))
        .build()
        .unwrap();
    let scope = Policy::new()
        .permit::<Recall>(
            &Principal::from_authenticated(caller.clone(), grant),
            &VaultSelector::All,
        )
        .unwrap()
        .scope()
        .clone();
    // A cursor sitting mid-way through `old_seq` (equal to the pruned max_seq)
    // must also be rejected so tombstones sharing `old_seq` cannot be skipped.
    let stale_cursor = encode_sync_seq_cursor(old_seq, "a").unwrap();
    let stale_res = memory_sync_repo::list_memory_sync_entries(
        &db,
        &MemorySyncQuery {
            cursor: Some(stale_cursor),
            limit: 50,
            vaults: VaultSelector::All,
        },
        &scope,
        &caller,
    )
    .await;
    assert!(matches!(stale_res, Err(HubError::InvalidCursor)));

    let fresh_page = memory_sync_repo::list_memory_sync_entries(
        &db,
        &MemorySyncQuery {
            cursor: None,
            limit: 50,
            vaults: VaultSelector::All,
        },
        &scope,
        &caller,
    )
    .await
    .unwrap();
    assert_eq!(fresh_page.items.len(), 1);
    assert_eq!(
        fresh_page.items.first().map(|e| e.id.as_str()),
        Some("tomb_new")
    );
}
