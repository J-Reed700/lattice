//! Round-2 regression tests for Memory Hub sync, tombstones, scope isolation,
//! reverse vault mappings, large memories, forwarding, provenance, and ingest.

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_reader::CasBlobReader;
use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::ingestor::{AdoptedDocumentIndexer, CasHubIngestor};
use crate::features::hub::manifest_adapter::SqlDocumentManifest;
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardJobHandler, MemoryForwardAction, MemoryForwardJobPayload,
    HUB_MEMORY_FORWARD_JOB_KIND,
};
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_sync_feed::SqlMemorySyncFeed;
use crate::features::hub::memory_writer::SqlMemoryWriter;
use crate::features::hub::provenance_lookup::SqlProvenanceLookup;
use crate::features::hub::pull_sync::HubPullSyncService;
use crate::features::hub::repository::grant_store;
use crate::features::hub::repository::pull_sync_store::{
    self, RemoteManifestDoc, RemoteMemorySyncEntry, RemoteVaultSummary,
};
use crate::features::hub::repository::spoke_store;
use crate::features::hub::review_queue::SqlReviewQueue;
use crate::features::hub::source_reader::HubSourceReader;
use crate::features::hub::spoke_client::RemoteMemorySyncScopeSummary;
use crate::features::hub::spoke_trigger::JobRuntimeSpokeTrigger;
use crate::features::hub::uplink::SpokeTokenProvider;
use crate::infrastructure::persistence::memory_ledger::{self, CorrectParams};
use crate::infrastructure::storage::ContentAddressedStorage;
use async_trait::async_trait;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use lattice_core::application::ports::{
    ContentAddressedStoragePort, HubSpokeTriggerPort, MemoryRevisionForwardKind,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus, NewJob};
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    Capability, CapabilitySet, ClientId, ContentDigest, EvidenceRef, FactKind, FactScope, Grant,
    GrantableSensitivity, HubResult, ImportFilename, ImportMeta, ImportRequest, InstanceId,
    MemoryId, MemorySyncQuery, MemorySyncStatus, OperationId, Passage, PassageQuery, Principal,
    ProposeRequest, QueueReason, RevisionAction, SearchPage, Sensitivity, Trust, Validity, VaultId,
    VaultSelector,
};
use lattice_hub::policy::{EffectiveScope, Policy, Recall};
use lattice_hub::ports::{
    AuditLog, BlobReader, DocumentManifest, Ingestor, MemorySyncFeed, PassageSearch,
};
use lattice_hub::{Hub, ReadPorts, SyncPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use url::Url;
use zeroize::Zeroizing;

struct EmptyPassageSearch;

#[async_trait]
impl PassageSearch for EmptyPassageSearch {
    async fn search(
        &self,
        _q: &PassageQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>> {
        Ok(SearchPage::ok(Vec::new()))
    }
}

struct StaticToken(Zeroizing<String>);

#[async_trait]
impl SpokeTokenProvider for StaticToken {
    async fn resolve(
        &self,
        _credential_ref: Option<&str>,
    ) -> lattice_core::shared::error::Result<Zeroizing<String>> {
        Ok(self.0.clone())
    }
}

struct RecordingIndexer(AtomicBool);

#[async_trait]
impl AdoptedDocumentIndexer for RecordingIndexer {
    async fn queue_indexing(
        &self,
        _document_id: &str,
        _library_path: &Path,
        _target_vault: Option<&str>,
    ) -> bool {
        self.0.store(true, Ordering::SeqCst);
        true
    }
}

async fn db() -> (Database, SqlitePool) {
    let pool = migrated_in_memory().await.unwrap();
    let database = Database::new(pool.clone());
    (database, pool)
}

async fn insert_space(pool: &SqlitePool, id: &str, name: &str, sensitivity: &str) {
    sqlx::query(
        "INSERT OR IGNORE INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(name)
    .bind(sensitivity)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_ready_conv(pool: &SqlitePool, conv_id: &str, space_id: &str) {
    sqlx::query(
        "INSERT OR IGNORE INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Chat', ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(conv_id)
    .bind(space_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT OR IGNORE INTO conversation_memory_state \
            (conversation_id, memory_revision, validity, schema_version) \
         VALUES (?, 1, 'ready', 1)",
    )
    .bind(conv_id)
    .execute(pool)
    .await
    .unwrap();
}

#[allow(clippy::too_many_arguments)]
async fn insert_memory(
    pool: &SqlitePool,
    conv_id: &str,
    space_id: &str,
    item_id: &str,
    kind: &str,
    label: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    updated_at: &str,
) {
    insert_ready_conv(pool, conv_id, space_id).await;
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 1, 1, '2026-12-01T00:00:00Z', ?)",
    )
    .bind(item_id)
    .bind(conv_id)
    .bind(kind)
    .bind(label)
    .bind(updated_at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key) \
         VALUES (?, ?, ?)",
    )
    .bind(item_id)
    .bind(scope_kind)
    .bind(scope_key)
    .execute(pool)
    .await
    .unwrap();
}

fn recall_scope(
    vaults: VaultSelector,
    ceiling: GrantableSensitivity,
    include_personal_memory: bool,
) -> EffectiveScope {
    let grant = Grant::builder()
        .read_vaults(vaults)
        .read_ceiling(Some(ceiling))
        .include_personal_memory(include_personal_memory)
        .capabilities(CapabilitySet::single(Capability::Recall))
        .build()
        .unwrap();
    let principal = Principal::from_authenticated(ClientId::new("test-cli").unwrap(), grant);
    Policy::new()
        .permit::<Recall>(&principal, &VaultSelector::All)
        .unwrap()
        .scope()
        .clone()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[tokio::test]
async fn bug1_local_forget_and_correct_survive_incremental_and_disconnect_rescan() {
    let temp = tempfile::tempdir().unwrap();
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &hub_pool,
        "hc1",
        "sp_work",
        "m_forget",
        "user_fact",
        "Hub fact to forget locally",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "hc1",
        "sp_work",
        "m_correct",
        "user_fact",
        "Hub fact to correct locally",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:01:00.000Z",
    )
    .await;

    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let created = grant_store::create_client(&hub_db, "bug1", &grant)
        .await
        .unwrap();
    let instance_id = InstanceId::new("hub-bug1").unwrap();
    let audit = BatchedAuditLog::start(hub_db.clone());
    let hub = Hub::builder(
        instance_id.clone(),
        ReadPorts {
            search: Arc::new(EmptyPassageSearch),
            reader: Arc::new(HubSourceReader::new(
                hub_db.clone(),
                Sensitivity::Personal,
                instance_id.clone(),
            )),
            recall: Arc::new(HubMemoryRecall::new(hub_db.clone(), instance_id.clone())),
        },
        Arc::new(audit.clone()) as Arc<dyn AuditLog>,
    )
    .with_sync(SyncPorts {
        manifest: Arc::new(SqlDocumentManifest::new(
            hub_db.clone(),
            Sensitivity::Personal,
            instance_id,
        )) as Arc<dyn DocumentManifest>,
        memory_feed: Arc::new(SqlMemorySyncFeed::new(hub_db.clone())) as Arc<dyn MemorySyncFeed>,
        blobs: Arc::new(CasBlobReader::new(hub_db.clone(), Sensitivity::Personal))
            as Arc<dyn BlobReader>,
    })
    .build();
    let auth: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(Arc::new(
        grant_store::SqlGrantStore::new(hub_db),
    )));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            lattice_mcp::router(hub, auth, OriginHostPolicy::loopback()),
        )
        .await;
    });
    let hub_url = Url::parse(&format!("http://{addr}")).unwrap();

    let (spoke_db, spoke_pool) = db().await;
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let svc = HubPullSyncService::new(spoke_db.clone(), cas, temp.path());
    svc.run_pull_sync(
        hub_url.clone(),
        Zeroizing::new(created.token.clone()),
        false,
    )
    .await
    .unwrap();

    let (local_forget_id, forget_conv): (String, String) = sqlx::query_as(
        "SELECT i.id, i.conversation_id FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         WHERE p.remote_memory_id = 'm_forget'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    let (local_correct_id, correct_conv): (String, String) = sqlx::query_as(
        "SELECT i.id, i.conversation_id FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         WHERE p.remote_memory_id = 'm_correct'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();

    let mut tx = spoke_db.begin_write().await.unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        &local_forget_id,
        &[&forget_conv],
        "2026-12-02T00:00:00.000Z",
        "manual_forget",
        None,
    )
    .await
    .unwrap();
    memory_ledger::correct_memory_tx(
        &mut tx,
        CorrectParams {
            write_conv_id: &correct_conv,
            target_id: &local_correct_id,
            target_owner_conv_id: &correct_conv,
            text: "Corrected locally",
            scope_kind: None,
            scope_key: None,
            keep_target_scope_if_none: true,
            valid_from: None,
            valid_until: None,
            verified_at: None,
            now: "2026-12-02T00:01:00.000Z",
            operation: "manual_correct",
            event_operation_id: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Incremental sync AND full disconnect rescan must preserve both local decisions.
    svc.run_pull_sync(
        hub_url.clone(),
        Zeroizing::new(created.token.clone()),
        false,
    )
    .await
    .unwrap();
    svc.run_pull_sync(hub_url, Zeroizing::new(created.token), true)
        .await
        .unwrap();

    let f_flag: i64 = sqlx::query_scalar(
        "SELECT COALESCE(forgotten, 0) FROM conversation_memory_attributes WHERE item_id = ?",
    )
    .bind(&local_forget_id)
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(f_flag, 1);

    let c_state: String =
        sqlx::query_scalar("SELECT state FROM conversation_memory_items WHERE id = ?")
            .bind(&local_correct_id)
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(c_state, "superseded");

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn bug1_spoke_trigger_forwards_revise_for_linked_memory() {
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &spoke_pool,
        "sc1",
        "sp_work",
        "m_linked",
        "user_fact",
        "Linked fact",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at) \
         VALUES ('hub-1', 'hub_mem_42', 'm_linked', '2026-12-01T00:00:00.000Z')",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some("https://hub.example.test".into()),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_secs(60));
    let trigger = JobRuntimeSpokeTrigger::new(spoke_db.clone(), jobs.clone());

    trigger
        .on_memory_revised(
            "m_linked",
            MemoryRevisionForwardKind::Correct,
            Some("m_linked_new"),
            Some("Updated statement"),
        )
        .await;
    trigger
        .on_memory_revised("m_linked", MemoryRevisionForwardKind::Forget, None, None)
        .await;
    trigger
        .on_memory_revised("m_linked", MemoryRevisionForwardKind::Verify, None, None)
        .await;
    trigger
        .on_memory_revised(
            "m_unlinked",
            MemoryRevisionForwardKind::Correct,
            Some("m_unlinked_new"),
            Some("Fallback remember"),
        )
        .await;

    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT requested_json FROM jobs WHERE kind = ? ORDER BY created_at ASC, id ASC",
    )
    .bind(HUB_MEMORY_FORWARD_JOB_KIND)
    .fetch_all(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 4);

    let payloads: Vec<MemoryForwardJobPayload> = rows
        .iter()
        .map(|raw| serde_json::from_str(raw).unwrap())
        .collect();
    assert!(payloads.iter().any(|p| matches!(
        &p.action,
        MemoryForwardAction::Revise {
            target_remote_memory_id,
            revision: RevisionAction::Correct { statement },
        } if target_remote_memory_id == "hub_mem_42" && statement == "Updated statement"
    )));
    assert!(payloads.iter().any(|p| matches!(
        &p.action,
        MemoryForwardAction::Revise {
            target_remote_memory_id,
            revision: RevisionAction::Forget,
        } if target_remote_memory_id == "hub_mem_42"
    )));
    assert!(payloads.iter().any(|p| matches!(
        &p.action,
        MemoryForwardAction::Revise {
            target_remote_memory_id,
            revision: RevisionAction::Verify,
        } if target_remote_memory_id == "hub_mem_42"
    )));
    assert!(payloads
        .iter()
        .any(|p| matches!(p.action, MemoryForwardAction::Remember)
            && p.memory_item_id == "m_unlinked_new"));
    jobs.close();
}

#[tokio::test]
async fn bug2_verified_at_preserved_across_two_consecutive_sync_runs() {
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &spoke_pool,
        "sc1",
        "sp_work",
        "local_v",
        "user_fact",
        "Original fact",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "UPDATE conversation_memory_attributes SET verified_at = '2026-12-01T05:00:00.000Z' \
         WHERE item_id = 'local_v'",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, origin) \
         VALUES ('hub-v', 'rem_v', 'local_v', '2026-12-01T00:00:00.000Z', 'hub')",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();

    let mk_entry =
        |statement: &str, updated_at: &str, verified_at: Option<&str>| RemoteMemorySyncEntry {
            id: "rem_v".into(),
            statement: statement.into(),
            kind: "user_fact".into(),
            scope_kind: "space".into(),
            vault_id: Some("sp_work".into()),
            status: "active".into(),
            valid_from: None,
            valid_until: None,
            verified_at: verified_at.map(str::to_owned),
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:00.000Z".into(),
            updated_at: updated_at.into(),
        };

    for (stmt, ts, ver, expected) in [
        (
            "Original fact",
            "2026-12-01T01:00:00.000Z",
            None,
            "2026-12-01T05:00:00.000Z",
        ),
        (
            "Edited fact",
            "2026-12-01T02:00:00.000Z",
            None,
            "2026-12-01T05:00:00.000Z",
        ),
        (
            "Edited fact",
            "2026-12-02T10:00:00.000Z",
            Some("2026-12-02T09:00:00.000Z"),
            "2026-12-02T09:00:00.000Z",
        ),
        (
            "Edited fact",
            "2026-12-03T00:00:00.000Z",
            Some("2026-12-01T01:00:00.000Z"),
            "2026-12-02T09:00:00.000Z",
        ),
    ] {
        pull_sync_store::reconcile_memory_page(
            &spoke_db,
            "hub-v",
            &[mk_entry(stmt, ts, ver)],
            Some(ts),
            true,
        )
        .await
        .unwrap();
        let got: Option<String> = sqlx::query_scalar(
            "SELECT verified_at FROM conversation_memory_attributes WHERE item_id = 'local_v'",
        )
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
        assert_eq!(got.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn bug3_hard_delete_conv_delete_and_unshare_emit_tombstones() {
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &hub_pool,
        "c_item_del",
        "sp_work",
        "m_del",
        "user_fact",
        "Direct delete me",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "c_conv_del",
        "sp_work",
        "m_conv_del",
        "user_fact",
        "Cascade delete me",
        None,
        None,
        "2026-12-01T00:01:00.000Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "c_item_del",
        "sp_work",
        "m_priv_del",
        "user_fact",
        "Private chat note",
        Some("conversation"),
        None,
        "2026-12-01T00:02:00.000Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "c_keep",
        "sp_work",
        "m_unshare",
        "user_fact",
        "Unshared fact",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:03:00.000Z",
    )
    .await;

    sqlx::query("DELETE FROM conversation_memory_items WHERE id IN ('m_del', 'm_priv_del')")
        .execute(&hub_pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM conversations WHERE id = 'c_conv_del'")
        .execute(&hub_pool)
        .await
        .unwrap();

    let mut tx = hub_db.begin_write().await.unwrap();
    memory_ledger::set_scope_tx(
        &mut tx,
        "m_unshare",
        Some("conversation"),
        None,
        &["c_keep"],
        "2026-12-02T00:00:00.000Z",
        "set_scope",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let feed = SqlMemorySyncFeed::new(hub_db);
    let page = feed
        .list_memory_sync(
            &MemorySyncQuery::new(VaultSelector::All),
            &recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, false),
            &ClientId::new("reader-a").unwrap(),
        )
        .await
        .unwrap();
    let mut ids: Vec<&str> = page.items.iter().map(|e| e.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["m_conv_del", "m_del", "m_unshare"]);
    for entry in &page.items {
        assert_eq!(entry.status, MemorySyncStatus::Forgotten);
        assert!(entry.statement.is_empty());
    }
    assert!(page.watermark.is_some());
}

#[tokio::test]
async fn bug3_scope_revocation_prunes_hub_copies_preserving_spoke_forwarded() {
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "v_revoked", "Revoked", "personal").await;
    for (local_id, remote_id, origin, skind, rvault) in [
        ("loc_hub_s", "rem_hub_s", "hub", "space", Some("v_revoked")),
        ("loc_hub_p", "rem_hub_p", "hub", "personal", None),
        (
            "loc_fwd_s",
            "rem_fwd_s",
            "spoke_forwarded",
            "space",
            Some("v_revoked"),
        ),
    ] {
        insert_memory(
            &spoke_pool,
            "sc_rev",
            "v_revoked",
            local_id,
            "user_fact",
            "Fact",
            Some(skind),
            rvault,
            "2026-12-01T00:00:00.000Z",
        )
        .await;
        sqlx::query(
            "INSERT INTO hub_pulled_memories \
                (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, \
                 origin, remote_scope_kind, remote_vault_id, tombstoned_by_hub) \
             VALUES ('hub-r', ?, ?, '2026-12-01T00:00:00.000Z', ?, ?, ?, 0)",
        )
        .bind(remote_id)
        .bind(local_id)
        .bind(origin)
        .bind(skind)
        .bind(rvault)
        .execute(&spoke_pool)
        .await
        .unwrap();
    }

    let pruned = pull_sync_store::reconcile_scope_revocations(
        &spoke_db,
        "hub-r",
        &RemoteMemorySyncScopeSummary {
            include_personal_memory: false,
            accessible_vaults: vec!["v_kept".into()],
        },
    )
    .await
    .unwrap();
    assert_eq!(pruned, 2);

    for (id, expect_forgotten) in [("loc_hub_s", 1), ("loc_hub_p", 1), ("loc_fwd_s", 0)] {
        let got: i64 = sqlx::query_scalar(
            "SELECT COALESCE(forgotten, 0) FROM conversation_memory_attributes WHERE item_id = ?",
        )
        .bind(id)
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
        assert_eq!(got, expect_forgotten, "unexpected forgotten state for {id}");
    }
}

#[tokio::test]
async fn bug4_reverse_vault_mapping_pulls_docs_and_memories_into_local_space() {
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "local_s", "Local Space", "personal").await;
    spoke_store::set_uplink_space_mapping(&spoke_db, "local_s", true, Some("remote_v"))
        .await
        .unwrap();

    let doc = RemoteManifestDoc {
        document_id: "rdoc_1".into(),
        sha256: sha256_hex(b"mapped doc"),
        filename: "mapped.txt".into(),
        title: "Mapped".into(),
        mime_type: Some("text/plain".into()),
        source_url: None,
        size_bytes: 10,
        vaults: vec![RemoteVaultSummary {
            id: "remote_v".into(),
            name: "Remote V".into(),
            sensitivity: Sensitivity::Personal,
        }],
        provenance_instance: "hub-m".into(),
        provenance_client: None,
        provenance_trust: Trust::Owner,
        provenance_observed_at: "2026-12-01T00:00:00Z".into(),
        created_at: "2026-12-01T00:00:00Z".into(),
        updated_at: "2026-12-01T00:00:00Z".into(),
    };
    let committed = pull_sync_store::commit_pulled_document(
        &spoke_db,
        &pull_sync_store::CommitPulledDocumentParams {
            local_document_id: "ldoc_1".into(),
            library_path: "/cas/mapped.txt".into(),
            doc,
        },
    )
    .await
    .unwrap();
    let doc_id = committed.document_id;
    assert!(committed.inserted);
    assert_eq!(committed.primary_local_space.as_deref(), Some("local_s"));

    pull_sync_store::reconcile_memory_page(
        &spoke_db,
        "hub-m",
        &[RemoteMemorySyncEntry {
            id: "rmem_1".into(),
            statement: "Mapped memory".into(),
            kind: "user_fact".into(),
            scope_kind: "space".into(),
            vault_id: Some("remote_v".into()),
            status: "active".into(),
            valid_from: None,
            valid_until: None,
            verified_at: None,
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
        }],
        Some("wm"),
        true,
    )
    .await
    .unwrap();

    let remote_space_exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM conversation_spaces WHERE id = 'remote_v'")
            .fetch_optional(&spoke_pool)
            .await
            .unwrap();
    assert!(remote_space_exists.is_none());

    let doc_space: String =
        sqlx::query_scalar("SELECT space_id FROM document_space_memberships WHERE document_id = ?")
            .bind(&doc_id)
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(doc_space, "local_s");

    let (mem_scope_key, stored_remote_vault): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT a.scope_key, p.remote_vault_id \
         FROM hub_pulled_memories p \
         JOIN conversation_memory_attributes a ON a.item_id = p.local_memory_id \
         WHERE p.remote_memory_id = 'rmem_1'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(mem_scope_key.as_deref(), Some("local_s"));
    assert_eq!(stored_remote_vault.as_deref(), Some("remote_v"));
}

#[tokio::test]
async fn bug5_twenty_kb_hub_memory_syncs_cleanly_over_http() {
    let temp = tempfile::tempdir().unwrap();
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    let big_stmt = "L".repeat(20_000);
    insert_memory(
        &hub_pool,
        "hc_big",
        "sp_work",
        "m_big",
        "user_fact",
        &big_stmt,
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;

    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let created = grant_store::create_client(&hub_db, "bug5", &grant)
        .await
        .unwrap();
    let instance_id = InstanceId::new("hub-big").unwrap();
    let audit = BatchedAuditLog::start(hub_db.clone());
    let hub = Hub::builder(
        instance_id.clone(),
        ReadPorts {
            search: Arc::new(EmptyPassageSearch),
            reader: Arc::new(HubSourceReader::new(
                hub_db.clone(),
                Sensitivity::Personal,
                instance_id.clone(),
            )),
            recall: Arc::new(HubMemoryRecall::new(hub_db.clone(), instance_id.clone())),
        },
        Arc::new(audit.clone()) as Arc<dyn AuditLog>,
    )
    .with_sync(SyncPorts {
        manifest: Arc::new(SqlDocumentManifest::new(
            hub_db.clone(),
            Sensitivity::Personal,
            instance_id,
        )) as Arc<dyn DocumentManifest>,
        memory_feed: Arc::new(SqlMemorySyncFeed::new(hub_db.clone())) as Arc<dyn MemorySyncFeed>,
        blobs: Arc::new(CasBlobReader::new(hub_db.clone(), Sensitivity::Personal))
            as Arc<dyn BlobReader>,
    })
    .build();
    let auth: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(Arc::new(
        grant_store::SqlGrantStore::new(hub_db),
    )));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            lattice_mcp::router(hub, auth, OriginHostPolicy::loopback()),
        )
        .await;
    });

    let (spoke_db, spoke_pool) = db().await;
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let svc = HubPullSyncService::new(spoke_db, cas, temp.path());
    let state = svc
        .run_pull_sync(
            Url::parse(&format!("http://{addr}")).unwrap(),
            Zeroizing::new(created.token),
            false,
        )
        .await
        .unwrap();
    assert_eq!(state.memories_synced, 1);

    let synced_len: i64 = sqlx::query_scalar(
        "SELECT length(i.label) FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         WHERE p.remote_memory_id = 'm_big'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(synced_len, 20_000);

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn bug6_cross_client_operation_id_isolation_and_recall_provenance() {
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &hub_pool,
        "hc_op",
        "sp_work",
        "m_op",
        "user_fact",
        "Client A fact",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO hub_memory_origins (item_id, client_id, operation_id, created_at) \
         VALUES ('m_op', 'client-a', 'secret-op-a', '2026-12-01T00:00:00.000Z')",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    let scope = recall_scope(VaultSelector::All, GrantableSensitivity::PERSONAL, false);
    let feed = SqlMemorySyncFeed::new(hub_db.clone());
    let page_a = feed
        .list_memory_sync(
            &MemorySyncQuery::new(VaultSelector::All),
            &scope,
            &ClientId::new("client-a").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        page_a.items[0]
            .origin_operation_id
            .as_ref()
            .map(OperationId::as_str),
        Some("secret-op-a")
    );

    let page_b = feed
        .list_memory_sync(
            &MemorySyncQuery::new(VaultSelector::All),
            &scope,
            &ClientId::new("client-b").unwrap(),
        )
        .await
        .unwrap();
    assert!(page_b.items[0].origin_operation_id.is_none());

    let recall = HubMemoryRecall::new(hub_db, InstanceId::new("hub-prov").unwrap());
    let fact = lattice_hub::ports::MemoryRecall::get_by_id(
        &recall,
        &MemoryId::new("m_op").unwrap(),
        &scope,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fact.provenance.trust, Trust::Client);
    assert_eq!(
        fact.provenance.client.as_ref().map(ClientId::as_str),
        Some("client-a")
    );
}

#[tokio::test]
async fn bug7_null_scope_plain_space_chat_forwards_and_private_skips() {
    let calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);
    let app = Router::new()
        .route(
            "/mcp",
            post(move |State(log): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                log.lock().unwrap().push(body);
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "structuredContent": {
                            "disposition": "applied",
                            "fact": { "id": "hub_mem_99" },
                            "alreadyExisted": false
                        }
                    }
                }))
            }),
        )
        .with_state(calls_srv);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_work", "Work", "personal").await;
    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(format!("http://{addr}")),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();
    insert_memory(
        &spoke_pool,
        "c_plain",
        "sp_work",
        "m_null_shared",
        "user_fact",
        "Shareable null-scope fact",
        None,
        None,
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    insert_memory(
        &spoke_pool,
        "c_plain",
        "sp_work",
        "m_private",
        "user_fact",
        "Private conversation note",
        Some("conversation"),
        None,
        "2026-12-01T00:01:00.000Z",
    )
    .await;

    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(50));
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        spoke_db.clone(),
        InstanceId::new("spoke-7").unwrap(),
        Arc::new(StaticToken(Zeroizing::new("tok".into()))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();

    for id in ["m_null_shared", "m_private"] {
        let requested = serde_json::to_value(MemoryForwardJobPayload {
            memory_item_id: id.into(),
            action: MemoryForwardAction::Remember,
            revision_nonce: None,
            hub_url: None,
        })
        .unwrap();
        let rec = jobs
            .submit(&NewJob {
                kind: HUB_MEMORY_FORWARD_JOB_KIND.into(),
                subject_id: Some(id.into()),
                operation_id: format!("op:{id}"),
                payload_hash: sha256_hex(requested.to_string().as_bytes()),
                requested,
                progress_total: 1,
                message: "forward".into(),
            })
            .await
            .unwrap();
        let mut done = false;
        for _ in 0..100 {
            let st = jobs.store().get(&rec.id).await.unwrap();
            if st.status == JobStatus::Completed {
                done = true;
                break;
            }
            assert_ne!(st.status, JobStatus::Failed, "job {id} failed: {st:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(done, "job {id} timed out");
    }

    assert_eq!(calls.lock().unwrap().len(), 1);
    let stored_remote: Option<String> =
        spoke_store::lookup_remote_memory_id(&spoke_db, "m_null_shared")
            .await
            .unwrap();
    assert_eq!(stored_remote.as_deref(), Some("hub_mem_99"));

    jobs.close();
    jobs.drain().await;
    server.abort();
}

#[tokio::test]
async fn resolved_status_updated_at_bumps_unindexed_reimport_and_client_evidence_queue() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &pool,
        "c1",
        "sp_work",
        "m_goal",
        "goal",
        "Ship memory hub",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;

    // `verify`, `set_scope`, `set_dates` all advance `updated_at`.
    for (step, ts) in [
        ("verify", "2026-12-01T01:00:00.000Z"),
        ("scope", "2026-12-01T02:00:00.000Z"),
        ("dates", "2026-12-01T03:00:00.000Z"),
    ] {
        let mut tx = database.begin_write().await.unwrap();
        match step {
            "verify" => memory_ledger::verify_memory_tx(&mut tx, "m_goal", &["c1"], ts, "v", None)
                .await
                .unwrap(),
            "scope" => memory_ledger::set_scope_tx(
                &mut tx,
                "m_goal",
                Some("space"),
                Some("sp_work"),
                &["c1"],
                ts,
                "s",
                None,
            )
            .await
            .unwrap(),
            _ => memory_ledger::set_dates_tx(
                &mut tx,
                "m_goal",
                Some("2026-12-01T00:00:00Z"),
                Some("2026-12-31T00:00:00Z"),
                &["c1"],
                ts,
                "d",
                None,
            )
            .await
            .unwrap(),
        }
        tx.commit().await.unwrap();
        let got: String = sqlx::query_scalar(
            "SELECT updated_at FROM conversation_memory_items WHERE id = 'm_goal'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(got, ts, "{step} did not bump updated_at");
    }

    // `resolve_memory_tx` produces `MemorySyncStatus::Resolved` with `forgotten = 0`.
    let mut tx = database.begin_write().await.unwrap();
    memory_ledger::resolve_memory_tx(
        &mut tx,
        "m_goal",
        &["c1"],
        "2026-12-01T04:00:00.000Z",
        "resolve",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let page = SqlMemorySyncFeed::new(database.clone())
        .list_memory_sync(
            &MemorySyncQuery::new(VaultSelector::All),
            &recall_scope(VaultSelector::All, GrantableSensitivity::PERSONAL, false),
            &ClientId::new("c-r").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.items[0].status, MemorySyncStatus::Resolved);
    let sup_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_suppressions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sup_count, 0);

    // Unindexed deduped re-import queues indexing.
    let temp = tempfile::tempdir().unwrap();
    let content = b"unindexed doc payload";
    let hex = sha256_hex(content);
    let digest = ContentDigest::from_bytes(Sha256::digest(content).into());
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")));
    let staging = FsBlobStaging::new(
        database.clone(),
        BlobStagingConfig::for_data_dir(temp.path()),
    );
    let indexer = Arc::new(RecordingIndexer(AtomicBool::new(false)));
    let ingestor = CasHubIngestor::new(
        database.clone(),
        cas.clone() as Arc<dyn ContentAddressedStoragePort>,
        staging,
        InstanceId::new("hub-ing").unwrap(),
    )
    .with_indexer(indexer.clone());
    let doc_path = temp.path().join("raw.txt");
    std::fs::write(&doc_path, content).unwrap();
    let imported = cas
        .import_file_named(&doc_path, &hex, "raw.txt")
        .await
        .unwrap();
    drop(imported.lease);
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, status, owner_conversation_id) \
         VALUES ('doc_unidx', ?, 'raw.txt', ?, '2026-12-01T00:00:00Z', ?, 'pending', NULL)",
    )
    .bind(imported.path.to_string_lossy().as_ref())
    .bind(content.len() as i64)
    .bind(&hex)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES ('doc_unidx', 'sp_work')")
        .execute(&pool)
        .await
        .unwrap();
    let write_scope = Policy::new()
        .permit::<lattice_hub::policy::Import>(
            &Principal::from_authenticated(
                ClientId::new("imp").unwrap(),
                Grant::builder()
                    .write_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
                    .capabilities(CapabilitySet::single(Capability::Import))
                    .build()
                    .unwrap(),
            ),
            &lattice_hub::ImportTarget::Vault(VaultId::new("sp_work").unwrap()),
        )
        .unwrap()
        .scope()
        .clone();
    let receipt = ingestor
        .import(
            &ClientId::new("imp").unwrap(),
            &write_scope,
            ImportRequest {
                blob: digest,
                meta: ImportMeta::new(ImportFilename::new("raw.txt").unwrap())
                    .with_target_vault(VaultId::new("sp_work").unwrap()),
            },
        )
        .await
        .unwrap();
    assert!(receipt.already_existed);
    assert!(receipt.indexing_queued);
    assert!(indexer.0.load(Ordering::SeqCst));

    // `Trust::Client` evidence must queue (never auto-accept).
    sqlx::query(
        "INSERT INTO document_provenance (document_id, instance_id, client_id, trust, observed_at) \
         VALUES ('doc_unidx', 'hub-ing', 'imp', 'client', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let audit = BatchedAuditLog::start(database.clone());
    let hub = Hub::builder(
        InstanceId::new("hub-ing").unwrap(),
        ReadPorts {
            search: Arc::new(EmptyPassageSearch),
            reader: Arc::new(HubSourceReader::new(
                database.clone(),
                Sensitivity::Personal,
                InstanceId::new("hub-ing").unwrap(),
            )),
            recall: Arc::new(HubMemoryRecall::new(
                database.clone(),
                InstanceId::new("hub-ing").unwrap(),
            )),
        },
        Arc::new(audit.clone()) as Arc<dyn AuditLog>,
    )
    .with_memory_writes(lattice_hub::MemoryWritePorts {
        queue: Arc::new(SqlReviewQueue::new(database.clone())),
        provenance: Arc::new(SqlProvenanceLookup::new(
            database.clone(),
            Sensitivity::Personal,
        )),
        writer: Some(Arc::new(SqlMemoryWriter::new(
            database.clone(),
            InstanceId::new("hub-ing").unwrap(),
        ))),
    })
    .build();
    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .write_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .auto_accept_pool_memory(true)
        .capabilities(CapabilitySet::single(Capability::Recall).with(Capability::Propose))
        .build()
        .unwrap();
    let created = grant_store::create_client(&database, "c-ev", &grant)
        .await
        .unwrap();
    let res = hub
        .propose(
            &Principal::from_authenticated(created.id, grant),
            ProposeRequest::new(
                OperationId::new("op_client_ev").unwrap(),
                "Client evidence claim",
                FactKind::Decision,
                FactScope::Space(VaultId::new("sp_work").unwrap()),
                Validity::default(),
                vec![EvidenceRef {
                    document_id: "doc_unidx".into(),
                    passage_id: None,
                    quote: None,
                }],
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.queue_reason, Some(QueueReason::UntrustedEvidence));
    audit.shutdown().await;
}

#[tokio::test]
async fn reviewer_r2_fixes_local_forget_revocation_personal_tombstone_web_path_and_revise_nonce() {
    // 1. Revocation after local forget must NOT set `tombstoned_by_hub = 1`, so re-grant stays forgotten.
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "v_rev", "Rev", "personal").await;
    insert_memory(
        &spoke_pool,
        "sc_r1",
        "v_rev",
        "loc_lf",
        "user_fact",
        "User forgot me",
        Some("space"),
        Some("v_rev"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, \
             origin, remote_scope_kind, remote_vault_id, tombstoned_by_hub) \
         VALUES ('hub-rf', 'rem_lf', 'loc_lf', '2026-12-01T00:00:00.000Z', 'hub', 'space', 'v_rev', 0)",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    let mut tx = spoke_db.begin_write().await.unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        "loc_lf",
        &["sc_r1"],
        "2026-12-01T01:00:00.000Z",
        "manual_forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let pruned = pull_sync_store::reconcile_scope_revocations(
        &spoke_db,
        "hub-rf",
        &RemoteMemorySyncScopeSummary {
            include_personal_memory: false,
            accessible_vaults: vec![],
        },
    )
    .await
    .unwrap();
    assert_eq!(pruned, 0);
    let tb_flag: i64 = sqlx::query_scalar(
        "SELECT tombstoned_by_hub FROM hub_pulled_memories WHERE remote_memory_id = 'rem_lf'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(tb_flag, 0);

    // Hub later sends `forgotten` then re-grants `active`: local forget still wins.
    for (status, ts) in [
        ("forgotten", "2026-12-01T02:00:00.000Z"),
        ("active", "2026-12-01T03:00:00.000Z"),
    ] {
        pull_sync_store::reconcile_memory_page(
            &spoke_db,
            "hub-rf",
            &[RemoteMemorySyncEntry {
                id: "rem_lf".into(),
                statement: "User forgot me".into(),
                kind: "user_fact".into(),
                scope_kind: "space".into(),
                vault_id: Some("v_rev".into()),
                status: status.into(),
                valid_from: None,
                valid_until: None,
                verified_at: None,
                origin_operation_id: None,
                created_at: "2026-12-01T00:00:00.000Z".into(),
                updated_at: ts.into(),
            }],
            Some(ts),
            true,
        )
        .await
        .unwrap();
    }
    let still_forgotten: i64 = sqlx::query_scalar(
        "SELECT COALESCE(forgotten, 0) FROM conversation_memory_attributes WHERE item_id = 'loc_lf'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(still_forgotten, 1);

    // 2. Personal tombstone from a `sensitive` space must NOT leak to a `Personal`-ceiling client.
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_per", "Per", "personal").await;
    insert_space(&hub_pool, "sp_sen", "Sen", "sensitive").await;
    insert_memory(
        &hub_pool,
        "c_per",
        "sp_per",
        "m_pers_ok",
        "user_fact",
        "Personal ok",
        Some("personal"),
        None,
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "c_sen",
        "sp_sen",
        "m_pers_sen",
        "user_fact",
        "Personal from sensitive",
        Some("personal"),
        None,
        "2026-12-01T00:01:00.000Z",
    )
    .await;
    let mut tx = hub_db.begin_write().await.unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        "m_pers_ok",
        &["c_per"],
        "2026-12-01T02:00:00.000Z",
        "forget",
        None,
    )
    .await
    .unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        "m_pers_sen",
        &["c_sen"],
        "2026-12-01T02:01:00.000Z",
        "forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let per_page = SqlMemorySyncFeed::new(hub_db)
        .list_memory_sync(
            &MemorySyncQuery::new(VaultSelector::All),
            &recall_scope(VaultSelector::All, GrantableSensitivity::PERSONAL, true),
            &ClientId::new("c-p").unwrap(),
        )
        .await
        .unwrap();
    let per_ids: Vec<&str> = per_page.items.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(per_ids, vec!["m_pers_ok"]);

    // 4. `find_existing_document_for_import` preserves `file_path` separately from `canonical_url`.
    let (ing_db, ing_pool) = db().await;
    insert_space(&ing_pool, "sp_web", "Web", "personal").await;
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, status, canonical_url, owner_conversation_id) \
         VALUES ('doc_web', '/cas/web.html', 'web.html', 42, '2026-12-01T00:00:00.000Z', 'abc123', 'pending', 'https://example.test/page', NULL)",
    )
    .execute(&ing_pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO document_space_memberships (document_id, space_id) VALUES ('doc_web', 'sp_web')",
    )
    .execute(&ing_pool)
    .await
    .unwrap();
    let web_scope = Policy::new()
        .permit::<lattice_hub::policy::Import>(
            &Principal::from_authenticated(
                ClientId::new("w").unwrap(),
                Grant::builder()
                    .write_vaults(VaultSelector::only([VaultId::new("sp_web").unwrap()]))
                    .capabilities(CapabilitySet::single(Capability::Import))
                    .build()
                    .unwrap(),
            ),
            &lattice_hub::ImportTarget::Vault(VaultId::new("sp_web").unwrap()),
        )
        .unwrap()
        .scope()
        .clone();
    let found = crate::features::hub::repository::ingest_repo::find_existing_document_for_import(
        &ing_db,
        "abc123",
        Some("sp_web"),
        &web_scope,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(found.file_path, "/cas/web.html");
    assert_eq!(
        found.path_or_url.as_deref(),
        Some("https://example.test/page")
    );
    assert!(found.needs_indexing);

    // 6. Repeated `Verify` / `Forget` enqueues distinct nonced `operation_id`s,
    //    and `accept_proposal` on `Revise::Correct` records `hub_memory_origins`.
    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_secs(60));
    let fwd_svc = crate::features::hub::memory_forwarding::HubMemoryForwardingService::new(
        spoke_db.clone(),
        jobs.clone(),
    );
    let j1 = fwd_svc
        .enqueue_revise("loc_v", "rem_v", RevisionAction::Verify)
        .await
        .unwrap();
    let j2 = fwd_svc
        .enqueue_revise("loc_v", "rem_v", RevisionAction::Verify)
        .await
        .unwrap();
    assert_ne!(j1, j2);
    jobs.close();

    let (prop_db, prop_pool) = db().await;
    insert_space(&prop_pool, "sp_prop", "Prop", "personal").await;
    insert_memory(
        &prop_pool,
        "cp1",
        "sp_prop",
        "m_target",
        "user_fact",
        "Old text",
        Some("space"),
        Some("sp_prop"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    let p_grant = Grant::builder()
        .write_vaults(VaultSelector::all())
        .capabilities(CapabilitySet::single(Capability::Revise))
        .build()
        .unwrap();
    let p_client = grant_store::create_client(&prop_db, "rev-client", &p_grant)
        .await
        .unwrap();
    let prop = lattice_hub::domain::Proposal {
        id: lattice_hub::domain::ProposalId::new("prop_corr_1").unwrap(),
        client_id: p_client.id.clone(),
        operation_id: OperationId::new("op_corr_origin_1").unwrap(),
        payload: lattice_hub::domain::ProposalPayload::Revise {
            target_memory_id: MemoryId::new("m_target").unwrap(),
            target_scope: FactScope::Space(VaultId::new("sp_prop").unwrap()),
            action: RevisionAction::Correct {
                statement: "New corrected text".into(),
            },
            reason: None,
            evidence: Vec::new(),
        },
        provenance: lattice_hub::domain::Provenance {
            instance: InstanceId::new("hub-p").unwrap(),
            client: Some(p_client.id),
            trust: Trust::Client,
            observed_at: chrono::Utc::now(),
        },
        evidence_trust: Trust::Untrusted,
        state: lattice_hub::domain::ProposalState::Pending,
        created_at: chrono::Utc::now(),
        decided_at: None,
    };
    crate::features::hub::repository::proposal_store::enqueue_proposal(&prop_db, &prop)
        .await
        .unwrap();
    let accepted =
        crate::features::hub::repository::proposal_store::accept_proposal(&prop_db, "prop_corr_1")
            .await
            .unwrap();
    let new_mem_id = accepted.memory_id.unwrap();
    let origin_op: String =
        sqlx::query_scalar("SELECT operation_id FROM hub_memory_origins WHERE item_id = ?")
            .bind(&new_mem_id)
            .fetch_one(&prop_pool)
            .await
            .unwrap();
    assert_eq!(origin_op, "op_corr_origin_1");
}

#[tokio::test]
async fn hub_pull_sync_and_ingest_do_not_deadlock_on_private_chat_attachment_cas_path() {
    use crate::features::hub::repository::ingest_repo::{self, AdoptDocumentParams};

    let payload = b"shared private attachment and hub document bytes";
    let sha = sha256_hex(payload);

    // 1. Hub pull sync (`commit_pulled_document`) colliding with a private chat attachment.
    let (spoke_db, spoke_pool) = db().await;
    let pull_cas_dir = tempfile::tempdir().unwrap();
    let hash_dir = pull_cas_dir.path().join(&sha);
    tokio::fs::create_dir_all(&hash_dir).await.unwrap();
    let attachment_path = hash_dir.join("secret.txt");
    tokio::fs::write(&attachment_path, payload).await.unwrap();
    let attachment_path_str = attachment_path.to_string_lossy().into_owned();

    sqlx::query(
        "INSERT INTO documents \
            (id, file_path, file_name, size_bytes, modified_at, checksum, status, owner_conversation_id) \
         VALUES ('chat_att_pull', ?, 'secret.txt', ?, '2026-12-01T00:00:00Z', ?, 'indexed', 'chat-private')",
    )
    .bind(&attachment_path_str)
    .bind(payload.len() as i64)
    .bind(&sha)
    .execute(&spoke_pool)
    .await
    .unwrap();

    let remote_doc = RemoteManifestDoc {
        document_id: "rdoc_collision".into(),
        sha256: sha.clone(),
        filename: "public.txt".into(),
        title: "Public".into(),
        mime_type: Some("text/plain".into()),
        source_url: None,
        size_bytes: payload.len() as u64,
        vaults: vec![RemoteVaultSummary {
            id: "sp_pull".into(),
            name: "Pull Space".into(),
            sensitivity: Sensitivity::Personal,
        }],
        provenance_instance: "hub-c".into(),
        provenance_client: None,
        provenance_trust: Trust::Owner,
        provenance_observed_at: "2026-12-01T00:00:00Z".into(),
        created_at: "2026-12-01T00:00:00Z".into(),
        updated_at: "2026-12-01T00:00:00Z".into(),
    };

    let committed = pull_sync_store::commit_pulled_document(
        &spoke_db,
        &pull_sync_store::CommitPulledDocumentParams {
            local_document_id: "ldoc_pull_1".into(),
            library_path: attachment_path_str.clone(),
            doc: remote_doc.clone(),
        },
    )
    .await
    .unwrap();
    assert!(committed.inserted);
    assert_eq!(committed.document_id, "ldoc_pull_1");
    assert_eq!(committed.primary_local_space.as_deref(), Some("sp_pull"));
    let pulled_id = committed.document_id;

    // Private attachment stays completely untouched and unexposed.
    let (att_owner, att_path, att_spaces): (Option<String>, String, i64) = sqlx::query_as(
        "SELECT d.owner_conversation_id, d.file_path, \
                (SELECT COUNT(*) FROM document_space_memberships m WHERE m.document_id = d.id) \
         FROM documents d WHERE d.id = 'chat_att_pull'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(att_owner.as_deref(), Some("chat-private"));
    assert_eq!(att_path, attachment_path_str);
    assert_eq!(att_spaces, 0);

    // Pulled document has its own non-colliding readable sibling file on disk.
    let (pulled_owner, pulled_path, pulled_name): (Option<String>, String, String) =
        sqlx::query_as(
            "SELECT owner_conversation_id, file_path, file_name FROM documents WHERE id = ?",
        )
        .bind(&pulled_id)
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(pulled_owner, None);
    assert_eq!(pulled_name, "public.txt");
    assert_eq!(pulled_path, committed.file_path);
    assert_ne!(pulled_path, attachment_path_str);
    assert_eq!(tokio::fs::read(&pulled_path).await.unwrap(), payload);

    // Retrying pull sync deduplicates against the new Library row and does NOT
    // leak an extra orphan alias file in the hash directory.
    let dedup = pull_sync_store::commit_pulled_document(
        &spoke_db,
        &pull_sync_store::CommitPulledDocumentParams {
            local_document_id: "ldoc_pull_2".into(),
            library_path: attachment_path_str,
            doc: remote_doc,
        },
    )
    .await
    .unwrap();
    assert!(!dedup.inserted);
    assert_eq!(dedup.document_id, pulled_id);
    assert_eq!(dedup.file_path, pulled_path);
    let pull_dir_entries = std::fs::read_dir(&hash_dir).unwrap().count();
    assert_eq!(
        pull_dir_entries, 2,
        "pull dedup retry must not leak orphan CAS alias files"
    );

    // 2. Hub ingest (`adopt_document_tx`) colliding with a private chat attachment.
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_ingest", "Ingest Space", "personal").await;
    let ingest_cas_dir = tempfile::tempdir().unwrap();
    let ingest_hash_dir = ingest_cas_dir.path().join(&sha);
    tokio::fs::create_dir_all(&ingest_hash_dir).await.unwrap();
    let ingest_att_path = ingest_hash_dir.join("private_note.txt");
    tokio::fs::write(&ingest_att_path, payload).await.unwrap();
    let ingest_att_path_str = ingest_att_path.to_string_lossy().into_owned();

    sqlx::query(
        "INSERT INTO documents \
            (id, file_path, file_name, size_bytes, modified_at, checksum, status, owner_conversation_id) \
         VALUES ('chat_att_ingest', ?, 'private_note.txt', ?, '2026-12-01T00:00:00Z', ?, 'indexed', 'chat-private')",
    )
    .bind(&ingest_att_path_str)
    .bind(payload.len() as i64)
    .bind(&sha)
    .execute(&hub_pool)
    .await
    .unwrap();

    let write_scope = Policy::new()
        .permit::<lattice_hub::policy::Import>(
            &Principal::from_authenticated(
                ClientId::new("spoke-ingest").unwrap(),
                Grant::builder()
                    .write_vaults(VaultSelector::only([VaultId::new("sp_ingest").unwrap()]))
                    .capabilities(CapabilitySet::single(Capability::Import))
                    .build()
                    .unwrap(),
            ),
            &lattice_hub::ImportTarget::Vault(VaultId::new("sp_ingest").unwrap()),
        )
        .unwrap()
        .scope()
        .clone();

    let adopt_params = AdoptDocumentParams {
        document_id: "hub_doc_1".into(),
        sha256: sha.clone(),
        library_path: ingest_att_path_str.clone(),
        filename: "ingested.txt".into(),
        mime_type: Some("text/plain".into()),
        size_bytes: payload.len() as u64,
        source_url: None,
        target_vault: Some("sp_ingest".into()),
        origin_instance: InstanceId::new("hub-i").unwrap(),
        client_id: ClientId::new("spoke-ingest").unwrap(),
        trust: Trust::Client,
    };

    // A failing/rejected ingest (e.g. non-existent target vault) must clean up
    // any freshly materialized alias file and leave only the original attachment.
    let mut bad_vault_params = adopt_params.clone();
    bad_vault_params.document_id = "hub_doc_bad".into();
    bad_vault_params.target_vault = Some("sp_does_not_exist".into());
    assert!(
        ingest_repo::adopt_document_tx(&hub_db, &bad_vault_params, &write_scope)
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_dir(&ingest_hash_dir).unwrap().count(),
        1,
        "failed ingest must unlink any freshly materialized CAS alias"
    );

    let adopted = ingest_repo::adopt_document_tx(&hub_db, &adopt_params, &write_scope)
        .await
        .unwrap();
    assert!(!adopted.already_existed);
    assert_eq!(adopted.document_id, "hub_doc_1");
    assert_ne!(adopted.file_path, ingest_att_path_str);
    assert_eq!(tokio::fs::read(&adopted.file_path).await.unwrap(), payload);

    // Private chat attachment stays untouched.
    let att_owner: Option<String> = sqlx::query_scalar(
        "SELECT owner_conversation_id FROM documents WHERE id = 'chat_att_ingest'",
    )
    .fetch_one(&hub_pool)
    .await
    .unwrap();
    assert_eq!(att_owner.as_deref(), Some("chat-private"));

    // Subsequent ingest of the same blob deduplicates against the adopted Library
    // row and does NOT leak an extra orphan alias file in the hash directory.
    let mut second_params = adopt_params;
    second_params.document_id = "hub_doc_2".into();
    let second = ingest_repo::adopt_document_tx(&hub_db, &second_params, &write_scope)
        .await
        .unwrap();
    assert!(second.already_existed);
    assert_eq!(second.document_id, "hub_doc_1");
    assert_eq!(second.file_path, adopted.file_path);
    assert_eq!(
        std::fs::read_dir(&ingest_hash_dir).unwrap().count(),
        2,
        "ingest dedup retry must not leak orphan CAS alias files"
    );
}
