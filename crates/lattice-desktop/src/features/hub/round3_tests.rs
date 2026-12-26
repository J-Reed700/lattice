//! Round-3 regression tests for upload stall watchdog, scope-change cursor
//! reset, locally authored `spoke_forwarded` ownership protection,
//! pending-proposal withdrawal/revision, resolved-copy hub forgets, forward-
//! compatible sync parsing, and non-creating admin DB opens.

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_reader::CasBlobReader;
use crate::features::hub::manifest_adapter::SqlDocumentManifest;
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardJobHandler, HUB_MEMORY_FORWARD_JOB_KIND,
};
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_sync_feed::SqlMemorySyncFeed;
use crate::features::hub::memory_writer::SqlMemoryWriter;
use crate::features::hub::provenance_lookup::SqlProvenanceLookup;
use crate::features::hub::pull_sync::HubPullSyncService;
use crate::features::hub::repository::{grant_store, proposal_store, pull_sync_store, spoke_store};
use crate::features::hub::review_queue::SqlReviewQueue;
use crate::features::hub::scope::encode_vault_selector;
use crate::features::hub::source_reader::HubSourceReader;
use crate::features::hub::spoke_client::{SpokeError, SpokeHttpClient};
use crate::features::hub::spoke_trigger::JobRuntimeSpokeTrigger;
use crate::features::hub::uplink::SpokeTokenProvider;
use crate::infrastructure::persistence::memory_ledger::{self, CorrectParams};
use crate::infrastructure::setup::database::open_existing_database_no_migrate;
use crate::infrastructure::storage::ContentAddressedStorage;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::StatusCode;
use axum::routing::put;
use axum::Router;
use lattice_core::application::ports::{
    ContentAddressedStoragePort, HubSpokeTriggerPort, MemoryRevisionForwardKind,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    Capability, CapabilitySet, ContentDigest, Grant, GrantableSensitivity, HubResult, InstanceId,
    Passage, PassageQuery, SearchPage, Sensitivity, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{
    AuditLog, BlobReader, DocumentManifest, MemorySyncFeed, MemoryWriter, PassageSearch,
    ProvenanceLookup, ReviewQueue,
};
use lattice_hub::{Hub, MemoryWritePorts, ReadPorts, SyncPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::sync::Arc;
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

pub(super) struct StaticToken(pub(super) Zeroizing<String>);

#[async_trait]
impl SpokeTokenProvider for StaticToken {
    async fn resolve(
        &self,
        _credential_ref: Option<&str>,
    ) -> lattice_core::shared::error::Result<Zeroizing<String>> {
        Ok(self.0.clone())
    }
}

pub(super) async fn test_db() -> (SqlitePool, Database) {
    let pool = migrated_in_memory().await.unwrap();
    let db = Database::new(pool.clone());
    (pool, db)
}

pub(super) async fn seed_space(pool: &SqlitePool, id: &str, name: &str, sensitivity: &str) {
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

pub(super) async fn seed_memory(
    pool: &SqlitePool,
    conv_id: &str,
    space_id: &str,
    item_id: &str,
    kind: &str,
    label: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    state: &str,
    ts: &str,
) {
    sqlx::query(
        "INSERT OR IGNORE INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Conv', ?, ?, ?)",
    )
    .bind(conv_id)
    .bind(space_id)
    .bind(ts)
    .bind(ts)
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

    let next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(created_at_sequence), 0) + 1 \
         FROM conversation_memory_items WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, state, created_at_sequence, changed_at_sequence, \
             created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(conv_id)
    .bind(kind)
    .bind(label)
    .bind(state)
    .bind(next_seq)
    .bind(next_seq)
    .bind(ts)
    .bind(ts)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO conversation_memory_attributes \
            (item_id, scope_kind, scope_key, forgotten) \
         VALUES (?, ?, ?, 0)",
    )
    .bind(item_id)
    .bind(scope_kind)
    .bind(scope_key)
    .execute(pool)
    .await
    .unwrap();
}

async fn seed_doc(
    pool: &SqlitePool,
    cas_root: &std::path::Path,
    doc_id: &str,
    filename: &str,
    bytes: &[u8],
    space_id: Option<&str>,
    ts: &str,
) -> String {
    let sha = hex::encode(Sha256::digest(bytes));
    let dir = cas_root.join(&sha);
    tokio::fs::create_dir_all(&dir).await.unwrap();
    let file_path = dir.join(filename);
    tokio::fs::write(&file_path, bytes).await.unwrap();

    sqlx::query(
        "INSERT INTO documents \
            (id, file_path, file_name, size_bytes, modified_at, indexed_at, \
             checksum, status, created_at, updated_at, source_type, owner_conversation_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'indexed', ?, ?, 'local', NULL)",
    )
    .bind(doc_id)
    .bind(file_path.to_string_lossy().as_ref())
    .bind(filename)
    .bind(bytes.len() as i64)
    .bind(ts)
    .bind(ts)
    .bind(&sha)
    .bind(ts)
    .bind(ts)
    .execute(pool)
    .await
    .unwrap();

    if let Some(sid) = space_id {
        sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)")
            .bind(doc_id)
            .bind(sid)
            .execute(pool)
            .await
            .unwrap();
        // Reset `updated_at` back to the requested fixture timestamp.
        sqlx::query("UPDATE documents SET updated_at = ? WHERE id = ?")
            .bind(ts)
            .bind(doc_id)
            .execute(pool)
            .await
            .unwrap();
    }
    sha
}

pub(super) async fn spawn_full_hub(
    hub_db: Database,
    instance_id: &str,
) -> (Url, tokio::task::JoinHandle<()>, BatchedAuditLog) {
    let inst = InstanceId::new(instance_id).unwrap();
    let audit_writer = BatchedAuditLog::start(hub_db.clone());
    let audit: Arc<dyn AuditLog> = Arc::new(audit_writer.clone());
    let hub = Hub::builder(
        inst.clone(),
        ReadPorts {
            search: Arc::new(EmptyPassageSearch),
            reader: Arc::new(HubSourceReader::new(
                hub_db.clone(),
                Sensitivity::Personal,
                inst.clone(),
            )),
            recall: Arc::new(HubMemoryRecall::new(hub_db.clone(), inst.clone())),
        },
        audit,
    )
    .with_memory_writes(MemoryWritePorts {
        queue: Arc::new(SqlReviewQueue::new(hub_db.clone())) as Arc<dyn ReviewQueue>,
        provenance: Arc::new(SqlProvenanceLookup::new(
            hub_db.clone(),
            Sensitivity::Personal,
        )) as Arc<dyn ProvenanceLookup>,
        writer: Some(
            Arc::new(SqlMemoryWriter::new(hub_db.clone(), inst.clone())) as Arc<dyn MemoryWriter>
        ),
    })
    .with_sync(SyncPorts {
        manifest: Arc::new(SqlDocumentManifest::new(
            hub_db.clone(),
            Sensitivity::Personal,
            inst,
        )) as Arc<dyn DocumentManifest>,
        memory_feed: Arc::new(SqlMemorySyncFeed::new(hub_db.clone())) as Arc<dyn MemorySyncFeed>,
        blobs: Arc::new(CasBlobReader::new(hub_db.clone(), Sensitivity::Personal))
            as Arc<dyn BlobReader>,
    })
    .build();

    let grant_store_impl = Arc::new(grant_store::SqlGrantStore::new(hub_db));
    let auth: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(grant_store_impl));
    let app = lattice_mcp::router(hub, auth, OriginHostPolicy::loopback());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = Url::parse(&format!("http://{addr}")).unwrap();
    (url, handle, audit_writer)
}

// An upload that keeps moving is covered in `upload_progress.rs`, on a paused
// clock: over a real socket the kernel can take the whole payload at once, and
// then how long the server needs to read it decides the result.
#[tokio::test]
async fn upload_to_a_hub_that_stops_reading_aborts_as_stalled() {
    let app = Router::new().route(
        "/v1/blobs/{sha}",
        put(|body: Body| async move {
            let _unread = body;
            std::future::pending::<StatusCode>().await
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let payload = vec![b'A'; 4 * 1024 * 1024];
    let file_path = tmp.path().join("blob.bin");
    tokio::fs::write(&file_path, &payload).await.unwrap();
    let digest = ContentDigest::from_bytes(Sha256::digest(&payload).into());

    let client = SpokeHttpClient::new(
        Url::parse(&format!("http://{addr}")).unwrap(),
        Zeroizing::new("tok".to_owned()),
    )
    .unwrap()
    .with_upload_idle_timeout(Duration::from_millis(100));
    let err = client
        .put_blob_file(&file_path, &digest)
        .await
        .expect_err("an upload the hub never answers must abort");
    assert!(
        matches!(&err, SpokeError::Transport(message) if message.contains("stalled"))
            && err.is_transient(),
        "expected a transient stall, got {err:?}"
    );

    server.abort();
}

#[tokio::test]
async fn scope_change_and_new_doc_link_pull_older_items_and_revoke_regrant_recovers() {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;
    let hub_cas_dir = tempfile::tempdir().unwrap();
    let spoke_cas_dir = tempfile::tempdir().unwrap();
    let spoke_tmp_dir = tempfile::tempdir().unwrap();

    seed_space(&hub_pool, "v_a", "Alpha", "personal").await;
    seed_space(&hub_pool, "v_b", "Beta", "personal").await;

    // Seed newer item in `v_a` and OLDER items in `v_b` + `personal` + unfiled.
    let sha_a = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_a",
        "alpha.txt",
        b"alpha body",
        Some("v_a"),
        "2026-12-05T00:00:00.000Z",
    )
    .await;
    let sha_b = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_b",
        "beta.txt",
        b"beta body",
        Some("v_b"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    let sha_later = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_later",
        "later.txt",
        b"linked later",
        None,
        "2026-11-01T00:00:00.000Z",
    )
    .await;

    seed_memory(
        &hub_pool,
        "c_a",
        "v_a",
        "mem_a",
        "user_fact",
        "Alpha memory",
        Some("space"),
        Some("v_a"),
        "active",
        "2026-12-05T00:00:00.000Z",
    )
    .await;
    seed_memory(
        &hub_pool,
        "c_b",
        "v_b",
        "mem_b",
        "goal",
        "Beta goal",
        Some("space"),
        Some("v_b"),
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    seed_memory(
        &hub_pool,
        "c_p",
        "v_a",
        "mem_personal",
        "preference",
        "Personal preference",
        Some("personal"),
        None,
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;

    // Initial grant: ONLY `v_a`, `include_personal_memory = false`.
    let initial_grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("v_a").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(false)
        .capabilities(CapabilitySet::single(Capability::Sync))
        .build()
        .unwrap();
    let client = grant_store::create_client(&hub_db, "spoke", &initial_grant)
        .await
        .unwrap();

    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-scope").await;
    let spoke_cas = Arc::new(ContentAddressedStorage::with_root(
        spoke_cas_dir.path().to_path_buf(),
    )) as Arc<dyn ContentAddressedStoragePort>;
    let sync = HubPullSyncService::new(spoke_db.clone(), spoke_cas, spoke_tmp_dir.path());

    // Sync 1: pulls `doc_a` + `mem_a`, advances cursors to 2026-12-05.
    let s1 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(s1.docs_synced, 1);
    assert_eq!(s1.memories_synced, 1);
    assert!(s1.last_scope_fingerprint.is_some());

    // Expand grant to include `v_b` AND `include_personal_memory = true`.
    let both_vaults_json = encode_vault_selector(&VaultSelector::only([
        VaultId::new("v_a").unwrap(),
        VaultId::new("v_b").unwrap(),
    ]))
    .unwrap();
    let only_a_json =
        encode_vault_selector(&VaultSelector::only([VaultId::new("v_a").unwrap()])).unwrap();
    sqlx::query(
        "UPDATE hub_grants SET read_vaults_json = ?, include_personal_memory = 1 \
         WHERE client_id = ?",
    )
    .bind(&both_vaults_json)
    .bind(client.id.as_str())
    .execute(&hub_pool)
    .await
    .unwrap();

    // Sync 2: scope fingerprint changed -> cursors reset automatically -> older
    // `doc_b`, `mem_b`, and `mem_personal` are ALL pulled!
    let s2 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(
        s2.docs_synced, 1,
        "older doc_b must be pulled on scope change"
    );
    assert_eq!(
        s2.memories_synced, 2,
        "older mem_b and mem_personal must both be pulled on scope change"
    );

    let has_doc_a: Option<String> =
        sqlx::query_scalar("SELECT id FROM documents WHERE checksum = ?")
            .bind(&sha_a)
            .fetch_optional(&spoke_pool)
            .await
            .unwrap();
    let has_doc_b: Option<String> =
        sqlx::query_scalar("SELECT id FROM documents WHERE checksum = ?")
            .bind(&sha_b)
            .fetch_optional(&spoke_pool)
            .await
            .unwrap();
    assert!(has_doc_a.is_some() && has_doc_b.is_some());

    // Link the older unfiled `doc_later` into already-granted `v_a`.
    // Trigger `trg_hub_sync_seq_memberships_ai` bumps `documents.sync_seq`.
    sqlx::query(
        "INSERT INTO document_space_memberships (document_id, space_id) VALUES ('doc_later', 'v_a')",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    // Sync 3 (no scope change): incremental manifest picks up `doc_later`!
    let s3 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(
        s3.docs_synced, 1,
        "older doc newly linked into granted vault must sync"
    );
    let has_doc_later: Option<String> =
        sqlx::query_scalar("SELECT id FROM documents WHERE checksum = ?")
            .bind(&sha_later)
            .fetch_optional(&spoke_pool)
            .await
            .unwrap();
    assert!(has_doc_later.is_some());

    // Resolve `mem_b` on the hub and sync so the spoke copy is in `resolved`
    // state before `v_b` is revoked.
    sqlx::query(
        "UPDATE conversation_memory_items \
         SET state = 'resolved', updated_at = '2026-12-06T00:00:00.000Z' \
         WHERE id = 'mem_b'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    sync.run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();

    // Sync 4: revoke `v_b`. Even though `mem_b` is `resolved` (not `active`),
    // revocation MUST forget it on the spoke!
    sqlx::query("UPDATE hub_grants SET read_vaults_json = ? WHERE client_id = ?")
        .bind(&only_a_json)
        .bind(client.id.as_str())
        .execute(&hub_pool)
        .await
        .unwrap();
    sync.run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    let mem_b_forgotten: i64 = sqlx::query_scalar(
        "SELECT a.forgotten FROM conversation_memory_attributes a \
         JOIN hub_pulled_memories p ON p.local_memory_id = a.item_id \
         WHERE p.remote_memory_id = 'mem_b'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(
        mem_b_forgotten, 1,
        "resolved hub copy must be forgotten when its vault is revoked"
    );

    // Sync 5: re-grant `v_b` later (with an active memory `mem_b2` older than cursor).
    seed_memory(
        &hub_pool,
        "c_b",
        "v_b",
        "mem_b2",
        "user_fact",
        "Beta active fact",
        Some("space"),
        Some("v_b"),
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query("UPDATE hub_grants SET read_vaults_json = ? WHERE client_id = ?")
        .bind(&both_vaults_json)
        .bind(client.id.as_str())
        .execute(&hub_pool)
        .await
        .unwrap();
    sync.run_pull_sync(hub_url, Zeroizing::new(client.token), false)
        .await
        .unwrap();
    let mem_b2_present: Option<String> = sqlx::query_scalar(
        "SELECT local_memory_id FROM hub_pulled_memories WHERE remote_memory_id = 'mem_b2'",
    )
    .fetch_optional(&spoke_pool)
    .await
    .unwrap();
    assert!(
        mem_b2_present.is_some(),
        "re-granting a previously revoked vault must pull its older memories"
    );

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn hub_never_overwrites_or_forgets_locally_authored_spoke_forwarded_memories() {
    let (spoke_pool, spoke_db) = test_db().await;
    seed_space(&spoke_pool, "sp_local", "Local", "personal").await;
    seed_memory(
        &spoke_pool,
        "conv_local",
        "sp_local",
        "m_local",
        "user_fact",
        "My local phrasing",
        Some("conversation"),
        None,
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "UPDATE conversation_memory_attributes \
         SET valid_from = '2026-01-01T00:00:00.000Z', valid_until = '2026-12-31T00:00:00.000Z' \
         WHERE item_id = 'm_local'",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();

    // Mark `m_local` as locally forwarded with `op_fwd_local`.
    spoke_store::record_forwarded_memory(
        &spoke_db,
        "m_local",
        "op_fwd_local",
        Some("prop_1"),
        None,
    )
    .await
    .unwrap();

    // 1. Hub sends active update with different text, shared space scope, and different dates.
    let active_entry = pull_sync_store::RemoteMemorySyncEntry {
        id: "hub_m_1".into(),
        statement: "Hub edited phrasing".into(),
        kind: "user_fact".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_local".into()),
        status: "active".into(),
        valid_from: Some("2025-01-01T00:00:00.000Z".into()),
        valid_until: None,
        verified_at: Some("2026-12-10T00:00:00.000Z".into()),
        origin_operation_id: Some("op_fwd_local".into()),
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: "2026-12-10T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-own", &[active_entry], None, true)
        .await
        .unwrap();

    // Local statement, private scope, and validity dates MUST remain untouched,
    // while `verified_at` advances monotonically and `remote_memory_id` backfills.
    let (label, scope_kind, valid_from, valid_until, verified_at, forgotten): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    ) = sqlx::query_as(
        "SELECT i.label, a.scope_kind, a.valid_from, a.valid_until, a.verified_at, a.forgotten \
         FROM conversation_memory_items i \
         JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = 'm_local'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(label, "My local phrasing");
    assert_eq!(scope_kind.as_deref(), Some("conversation"));
    assert_eq!(valid_from.as_deref(), Some("2026-01-01T00:00:00.000Z"));
    assert_eq!(valid_until.as_deref(), Some("2026-12-31T00:00:00.000Z"));
    assert_eq!(verified_at.as_deref(), Some("2026-12-10T00:00:00.000Z"));
    assert_eq!(forgotten, 0);

    let backfilled_remote = spoke_store::lookup_remote_memory_id(&spoke_db, "m_local")
        .await
        .unwrap();
    assert_eq!(backfilled_remote.as_deref(), Some("hub_m_1"));

    // 2. Hub later forgets/deletes `hub_m_1` (or another client calls `revise forget`).
    // Spoke's locally authored original `m_local` MUST NOT be forgotten!
    let tombstone = pull_sync_store::RemoteMemorySyncEntry {
        id: "hub_m_1".into(),
        statement: String::new(),
        kind: "user_fact".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_local".into()),
        status: "forgotten".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: Some("op_fwd_local".into()),
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: "2026-12-11T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-own", &[tombstone], None, true)
        .await
        .unwrap();

    let (still_state, still_forgotten): (String, i64) = sqlx::query_as(
        "SELECT i.state, a.forgotten \
         FROM conversation_memory_items i \
         JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = 'm_local'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(still_state, "active");
    assert_eq!(still_forgotten, 0);
}

/// Forgets a memory of chat `c1` on this device, as the app does before it tells the Hub.
pub(super) async fn forget_locally(db: &Database, id: &str) {
    let mut tx = db.begin_write().await.unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        id,
        &["c1"],
        "2026-12-02T00:00:00.000Z",
        "user_forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn forget_and_correct_while_hub_proposal_pending_withdraws_or_revises_cleanly() {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;

    seed_space(&hub_pool, "sp_shared", "Shared", "personal").await;
    seed_space(&spoke_pool, "sp_shared", "Shared", "personal").await;

    let spoke_grant = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .write_vaults(VaultSelector::all())
        .capabilities(CapabilitySet::from_iter([
            Capability::Recall,
            Capability::Propose,
            Capability::Revise,
            Capability::Sync,
        ]))
        .build()
        .unwrap();
    let spoke_client = grant_store::create_client(&hub_db, "spoke-a", &spoke_grant)
        .await
        .unwrap();
    let other_client = grant_store::create_client(&hub_db, "spoke-b", &spoke_grant)
        .await
        .unwrap();

    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-pending").await;

    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(hub_url.to_string()),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(20));
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        spoke_db.clone(),
        InstanceId::new("spoke-inst").unwrap(),
        Arc::new(StaticToken(Zeroizing::new(spoke_client.token.clone()))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();
    let trigger = JobRuntimeSpokeTrigger::new(spoke_db.clone(), Arc::clone(&jobs));

    // Seed 3 `user_fact` items (user_facts ALWAYS queue for owner review).
    for (id, label) in [
        ("m1", "Forgotten before accept"),
        ("m2", "Corrected before accept"),
        ("m3", "Accepted right before forget"),
    ] {
        seed_memory(
            &spoke_pool,
            "c1",
            "sp_shared",
            id,
            "user_fact",
            label,
            Some("space"),
            Some("sp_shared"),
            "active",
            "2026-12-01T00:00:00.000Z",
        )
        .await;
        trigger.on_memory_committed(id).await;
    }

    // Wait for all 3 `Remember` jobs to complete and queue pending proposals on hub.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let pending: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM hub_proposals WHERE state = 'pending'")
                    .fetch_one(&hub_pool)
                    .await
                    .unwrap();
            let recorded: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM hub_forwarded_memories WHERE proposal_id IS NOT NULL",
            )
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
            if pending == 3 && recorded == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("all 3 initial remember jobs must queue pending proposals");

    let p1: String = sqlx::query_scalar(
        "SELECT proposal_id FROM hub_forwarded_memories WHERE local_memory_id = 'm1'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    let p2: String = sqlx::query_scalar(
        "SELECT proposal_id FROM hub_forwarded_memories WHERE local_memory_id = 'm2'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    let p3: String = sqlx::query_scalar(
        "SELECT proposal_id FROM hub_forwarded_memories WHERE local_memory_id = 'm3'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();

    // Cross-client isolation: `spoke-b` MUST NOT withdraw `spoke-a`'s proposal!
    let other_http =
        SpokeHttpClient::new(hub_url.clone(), Zeroizing::new(other_client.token)).unwrap();
    let other_err = other_http
        .withdraw_proposal(&p2)
        .await
        .expect_err("other client must not withdraw spoke-a's proposal");
    assert!(
        matches!(other_err, SpokeError::NotFound(_)),
        "expected domain NotFound, got {other_err:?}"
    );

    // (a) Forget `m1` while `p1` is still pending -> withdraws `p1` to `rejected`.
    forget_locally(&spoke_db, "m1").await;
    trigger
        .on_memory_revised("m1", MemoryRevisionForwardKind::Forget, None, None)
        .await;

    // (b) Correct `m2` -> `m2_new` while `p2` is still pending -> withdraws `p2`
    // and submits ONLY `m2_new` (never keeps both old and new pending!).
    let m2_new_id = {
        let mut tx = spoke_db.begin_write().await.unwrap();
        let new_id = memory_ledger::correct_memory_tx(
            &mut tx,
            CorrectParams {
                write_conv_id: "c1",
                target_id: "m2",
                target_owner_conv_id: "c1",
                text: "Corrected statement only",
                scope_kind: None,
                scope_key: None,
                keep_target_scope_if_none: true,
                valid_from: None,
                valid_until: None,
                verified_at: None,
                now: "2026-12-02T00:00:00.000Z",
                operation: "user_correct",
                event_operation_id: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        new_id
    };
    trigger
        .on_memory_revised(
            "m2",
            MemoryRevisionForwardKind::Correct,
            Some(&m2_new_id),
            Some("Corrected statement only"),
        )
        .await;

    // (c) Race: hub owner accepts `p3` BEFORE spoke forgets `m3`.
    let accepted_p3 = proposal_store::accept_proposal(&hub_db, &p3).await.unwrap();
    let hub_m3_id = accepted_p3.memory_id.unwrap();
    let orig_op_m3: String = sqlx::query_scalar(
        "SELECT operation_id FROM hub_forwarded_memories WHERE local_memory_id = 'm3'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    forget_locally(&spoke_db, "m3").await;
    trigger
        .on_memory_revised("m3", MemoryRevisionForwardKind::Forget, None, None)
        .await;

    // Wait for all 3 revision jobs to finish.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let unfinished: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM jobs \
                 WHERE kind = ? AND status NOT IN ('completed', 'failed', 'cancelled')",
            )
            .bind(HUB_MEMORY_FORWARD_JOB_KIND)
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
            if unfinished == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("pending revision jobs must finish");

    // Verify (a): `p1` is rejected (withdrawn before acceptance).
    let p1_state: String = sqlx::query_scalar("SELECT state FROM hub_proposals WHERE id = ?")
        .bind(&p1)
        .fetch_one(&hub_pool)
        .await
        .unwrap();
    assert_eq!(p1_state, "rejected");

    // Verify (b): `p2` is rejected and ONLY `m2_new` is pending as a `remember`.
    let p2_state: String = sqlx::query_scalar("SELECT state FROM hub_proposals WHERE id = ?")
        .bind(&p2)
        .fetch_one(&hub_pool)
        .await
        .unwrap();
    assert_eq!(p2_state, "rejected");
    let pending_payloads: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM hub_proposals WHERE state = 'pending' ORDER BY created_at ASC",
    )
    .fetch_all(&hub_pool)
    .await
    .unwrap();
    assert_eq!(
        pending_payloads.len(),
        2,
        "expected exactly 1 replacement remember (`m2_new`) + 1 revise-forget (`hub_m3_id`), got {pending_payloads:?}"
    );
    assert!(
        pending_payloads
            .iter()
            .any(|j| j.contains("Corrected statement only")),
        "replacement remember proposal missing"
    );
    assert!(
        pending_payloads
            .iter()
            .any(|j| j.contains(&hub_m3_id) && j.contains("forget")),
        "follow-up revise(Forget) for already-accepted p3 missing"
    );

    // Verify (e): `m3`'s original `operation_id` was NEVER overwritten by `Forget`!
    let after_op_m3: String = sqlx::query_scalar(
        "SELECT operation_id FROM hub_forwarded_memories WHERE local_memory_id = 'm3'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(after_op_m3, orig_op_m3);

    jobs.close();
    jobs.drain().await;
    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn unknown_sync_entries_skip_cleanly_and_resolved_hub_copy_honors_forget() {
    let (spoke_pool, spoke_db) = test_db().await;
    seed_space(&spoke_pool, "sp_1", "Space 1", "personal").await;

    let page1 = vec![
        pull_sync_store::RemoteMemorySyncEntry {
            id: "future_status".into(),
            statement: "Future status".into(),
            kind: "user_fact".into(),
            scope_kind: "space".into(),
            vault_id: Some("sp_1".into()),
            status: "archived_v2".into(),
            valid_from: None,
            valid_until: None,
            verified_at: None,
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:00.000Z".into(),
            updated_at: "2026-12-01T00:00:00.000Z".into(),
        },
        pull_sync_store::RemoteMemorySyncEntry {
            id: "future_scope".into(),
            statement: "Future scope".into(),
            kind: "user_fact".into(),
            scope_kind: "organization".into(),
            vault_id: Some("sp_1".into()),
            status: "active".into(),
            valid_from: None,
            valid_until: None,
            verified_at: None,
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:01.000Z".into(),
            updated_at: "2026-12-01T00:00:01.000Z".into(),
        },
        pull_sync_store::RemoteMemorySyncEntry {
            id: "future_kind".into(),
            statement: "Future kind".into(),
            kind: "future_kind_v2".into(),
            scope_kind: "space".into(),
            vault_id: Some("sp_1".into()),
            status: "active".into(),
            valid_from: None,
            valid_until: None,
            verified_at: None,
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:02.000Z".into(),
            updated_at: "2026-12-01T00:00:02.000Z".into(),
        },
        pull_sync_store::RemoteMemorySyncEntry {
            id: "valid_goal".into(),
            statement: "Finish release".into(),
            kind: "goal".into(),
            scope_kind: "space".into(),
            vault_id: Some("sp_1".into()),
            status: "active".into(),
            valid_from: None,
            valid_until: None,
            verified_at: None,
            origin_operation_id: None,
            created_at: "2026-12-01T00:00:03.000Z".into(),
            updated_at: "2026-12-01T00:00:03.000Z".into(),
        },
    ];

    let counts =
        pull_sync_store::reconcile_memory_page(&spoke_db, "hub-fwd", &page1, Some("cur_1"), true)
            .await
            .expect("unknown future entries must be skipped without stalling page");
    assert_eq!(counts.synced, 1);

    let state_after = pull_sync_store::load_sync_state(&spoke_db).await.unwrap();
    assert_eq!(state_after.memory_cursor.as_deref(), Some("cur_1"));

    // Resolve `valid_goal`, then forget it on the hub -> resolved copy MUST become forgotten.
    let resolve_entry = pull_sync_store::RemoteMemorySyncEntry {
        id: "valid_goal".into(),
        statement: "Finish release".into(),
        kind: "goal".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_1".into()),
        status: "resolved".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:03.000Z".into(),
        updated_at: "2026-12-02T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-fwd", &[resolve_entry], None, true)
        .await
        .unwrap();

    let (mid_state, mid_forgotten): (String, i64) = sqlx::query_as(
        "SELECT i.state, a.forgotten \
         FROM conversation_memory_items i \
         JOIN conversation_memory_attributes a ON a.item_id = i.id \
         JOIN hub_pulled_memories p ON p.local_memory_id = i.id \
         WHERE p.remote_memory_id = 'valid_goal'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(mid_state, "resolved");
    assert_eq!(mid_forgotten, 0);

    let forget_entry = pull_sync_store::RemoteMemorySyncEntry {
        id: "valid_goal".into(),
        statement: String::new(),
        kind: "goal".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_1".into()),
        status: "forgotten".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:03.000Z".into(),
        updated_at: "2026-12-03T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-fwd", &[forget_entry], None, true)
        .await
        .unwrap();

    let final_forgotten: i64 = sqlx::query_scalar(
        "SELECT a.forgotten \
         FROM conversation_memory_attributes a \
         JOIN hub_pulled_memories p ON p.local_memory_id = a.item_id \
         WHERE p.remote_memory_id = 'valid_goal'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(
        final_forgotten, 1,
        "resolved hub copy must become forgotten when hub later forgets it"
    );
}

#[tokio::test]
async fn open_existing_database_no_migrate_refuses_missing_db_without_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    let missing_db = dir.path().join("typo_dir").join("lattice.db");
    assert!(
        open_existing_database_no_migrate(missing_db.clone())
            .await
            .is_err(),
        "must refuse non-existent database"
    );
    assert!(
        !missing_db.exists(),
        "admin DB open must never create a database on a missing path"
    );
}

#[tokio::test]
async fn sync_seq_handles_mixed_timestamp_formats_restricted_removal_and_ungranted_sensitivity_drop(
) {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;
    let hub_cas_dir = tempfile::tempdir().unwrap();
    let spoke_cas_dir = tempfile::tempdir().unwrap();
    let spoke_tmp_dir = tempfile::tempdir().unwrap();

    seed_space(&hub_pool, "v_a", "Alpha", "personal").await;
    seed_space(&hub_pool, "v_restricted", "Secret", "restricted").await;
    seed_space(&hub_pool, "v_ungranted", "Other", "restricted").await;

    // Seed 1 visible doc + 2 hidden docs + 1 hidden personal memory BEFORE Sync 1.
    let _sha_init = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_init",
        "init.txt",
        b"initial doc",
        Some("v_a"),
        "2026-12-21T08:40:00.000Z",
    )
    .await;
    let sha_unrestricted = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_unrestricted",
        "unrestricted.txt",
        b"was restricted",
        Some("v_a"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO document_space_memberships (document_id, space_id) \
         VALUES ('doc_unrestricted', 'v_restricted')",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    let sha_ungranted_drop = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_ungranted_drop",
        "ungranted.txt",
        b"was in restricted ungranted space",
        Some("v_a"),
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO document_space_memberships (document_id, space_id) \
         VALUES ('doc_ungranted_drop', 'v_ungranted')",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    seed_memory(
        &hub_pool,
        "c_ungranted",
        "v_ungranted",
        "mem_p_src",
        "preference",
        "Personal fact from initially restricted space",
        Some("personal"),
        None,
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;

    // Grant ONLY `v_a` + `include_personal_memory = true` (does NOT include `v_ungranted`).
    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("v_a").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .capabilities(CapabilitySet::single(Capability::Sync))
        .build()
        .unwrap();
    let client = grant_store::create_client(&hub_db, "spoke-seq", &grant)
        .await
        .unwrap();
    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-seq").await;
    let spoke_cas = Arc::new(ContentAddressedStorage::with_root(
        spoke_cas_dir.path().to_path_buf(),
    )) as Arc<dyn ContentAddressedStoragePort>;
    let sync = HubPullSyncService::new(spoke_db.clone(), spoke_cas, spoke_tmp_dir.path());

    // Sync 1: only `doc_init` is visible.
    let s1 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(s1.docs_synced, 1);
    assert_eq!(s1.memories_synced, 0);

    // 1. Mixed timestamp format on same day (indexing completion writes space format
    //    `2026-12-21 08:41:00` which sorts lexicographically BEFORE `2026-12-21T08:40:00.000Z`).
    let sha_indexed = seed_doc(
        &hub_pool,
        hub_cas_dir.path(),
        "doc_indexed",
        "indexed.txt",
        b"uploaded then indexed",
        Some("v_a"),
        "2026-12-21T08:40:00.000Z",
    )
    .await;
    sqlx::query(
        "UPDATE documents SET status = 'indexed', updated_at = '2026-12-21 08:41:00' \
         WHERE id = 'doc_indexed'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    // 2. Remove `doc_unrestricted` from `v_restricted`.
    sqlx::query(
        "DELETE FROM document_space_memberships \
         WHERE document_id = 'doc_unrestricted' AND space_id = 'v_restricted'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    // 3. Lower sensitivity of UNGRANTED space `v_ungranted` -> exposes BOTH
    //    `doc_ungranted_drop` AND personal memory `mem_p_src` without changing
    //    the client's grant or accessible_vaults!
    sqlx::query("UPDATE conversation_spaces SET sensitivity = 'personal' WHERE id = 'v_ungranted'")
        .execute(&hub_pool)
        .await
        .unwrap();

    // Sync 2 (incremental, zero grant changes): `sync_seq` picks up ALL 3 docs + `mem_p_src`!
    let s2 = sync
        .run_pull_sync(hub_url, Zeroizing::new(client.token), false)
        .await
        .unwrap();
    assert_eq!(
        s2.docs_synced, 3,
        "all 3 newly visible/indexed docs must sync incrementally via sync_seq"
    );
    assert_eq!(
        s2.memories_synced, 1,
        "personal memory exposed by source-space sensitivity drop must sync via sync_seq"
    );

    for sha in [&sha_indexed, &sha_unrestricted, &sha_ungranted_drop] {
        let found: Option<String> =
            sqlx::query_scalar("SELECT id FROM documents WHERE checksum = ?")
                .bind(sha)
                .fetch_optional(&spoke_pool)
                .await
                .unwrap();
        assert!(found.is_some(), "expected document with sha {sha}");
    }

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn locally_corrected_hub_copy_never_resurrects_after_hub_forget_and_reactivation() {
    let (spoke_pool, spoke_db) = test_db().await;
    seed_space(&spoke_pool, "sp_c", "Space C", "personal").await;

    // 1. Pull active hub memory `hub_c1`.
    let active_v1 = pull_sync_store::RemoteMemorySyncEntry {
        id: "hub_c1".into(),
        statement: "Original hub claim".into(),
        kind: "user_fact".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_c".into()),
        status: "active".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: "2026-12-01T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-corr", &[active_v1], None, true)
        .await
        .unwrap();

    let (local_id, conv_id): (String, String) = sqlx::query_as(
        "SELECT p.local_memory_id, i.conversation_id \
         FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         WHERE p.remote_memory_id = 'hub_c1'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();

    // 2. User locally corrects `local_id` -> `local_id` becomes `state = 'superseded'`.
    {
        let mut tx = spoke_db.begin_write().await.unwrap();
        let _ = memory_ledger::correct_memory_tx(
            &mut tx,
            CorrectParams {
                write_conv_id: &conv_id,
                target_id: &local_id,
                target_owner_conv_id: &conv_id,
                text: "User corrected claim",
                scope_kind: None,
                scope_key: None,
                keep_target_scope_if_none: true,
                valid_from: None,
                valid_until: None,
                verified_at: None,
                now: "2026-12-02T00:00:00.000Z",
                operation: "user_correct",
                event_operation_id: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    // 3. Hub forgets `hub_c1`: local superseded copy gets forgotten, but
    //    `tombstoned_by_hub` MUST stay `0` so it cannot resurrect later!
    let hub_forget = pull_sync_store::RemoteMemorySyncEntry {
        id: "hub_c1".into(),
        statement: String::new(),
        kind: "user_fact".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_c".into()),
        status: "forgotten".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: "2026-12-03T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-corr", &[hub_forget], None, true)
        .await
        .unwrap();

    let (forgotten_after_tb, tb_flag): (i64, i64) = sqlx::query_as(
        "SELECT a.forgotten, p.tombstoned_by_hub \
         FROM conversation_memory_attributes a \
         JOIN hub_pulled_memories p ON p.local_memory_id = a.item_id \
         WHERE p.remote_memory_id = 'hub_c1'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(forgotten_after_tb, 1);
    assert_eq!(
        tb_flag, 0,
        "forgetting a locally superseded copy must NOT set tombstoned_by_hub=1"
    );

    // 4. Hub re-grants / reactivates `hub_c1`: MUST NOT resurrect beside correction!
    let hub_reactivate = pull_sync_store::RemoteMemorySyncEntry {
        id: "hub_c1".into(),
        statement: "Original hub claim".into(),
        kind: "user_fact".into(),
        scope_kind: "space".into(),
        vault_id: Some("sp_c".into()),
        status: "active".into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: "2026-12-04T00:00:00.000Z".into(),
    };
    pull_sync_store::reconcile_memory_page(&spoke_db, "hub-corr", &[hub_reactivate], None, true)
        .await
        .unwrap();

    let still_forgotten: i64 = sqlx::query_scalar(
        "SELECT forgotten FROM conversation_memory_attributes WHERE item_id = ?",
    )
    .bind(&local_id)
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(
        still_forgotten, 1,
        "locally corrected memory must stay forgotten after hub forget + re-grant/reactivation"
    );
}

#[tokio::test]
async fn in_flight_remember_retry_withdraws_pending_proposal_and_plain_404_is_not_not_found() {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;
    seed_space(&hub_pool, "sp_r", "Retry", "personal").await;
    seed_space(&spoke_pool, "sp_r", "Retry", "personal").await;

    let grant = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .write_vaults(VaultSelector::all())
        .capabilities(CapabilitySet::from_iter([
            Capability::Recall,
            Capability::Propose,
            Capability::Revise,
        ]))
        .build()
        .unwrap();
    let client = grant_store::create_client(&hub_db, "spoke-retry", &grant)
        .await
        .unwrap();
    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-retry").await;

    // 1. Seed a pending proposal directly via the spoke client, record it in
    //    `hub_forwarded_memories`, and forget the local item (simulating a
    //    transient failure mid-in-flight-withdrawal before retry).
    seed_memory(
        &spoke_pool,
        "c_r",
        "sp_r",
        "m_retry",
        "user_fact",
        "Forgotten during in-flight remember",
        Some("space"),
        Some("sp_r"),
        "active",
        "2026-12-01T00:00:00.000Z",
    )
    .await;
    let spoke_http =
        SpokeHttpClient::new(hub_url.clone(), Zeroizing::new(client.token.clone())).unwrap();
    let req = lattice_hub::domain::ProposeRequest::new(
        lattice_hub::domain::OperationId::new("op_in_flight_1").unwrap(),
        "Forgotten during in-flight remember",
        lattice_hub::domain::FactKind::UserFact,
        lattice_hub::domain::FactScope::Space(VaultId::new("sp_r").unwrap()),
        lattice_hub::domain::Validity::default(),
        Vec::new(),
    )
    .unwrap();
    let outcome = spoke_http.remember(&req).await.unwrap();
    let prop_id = outcome.proposal_id.expect("user_fact must queue");
    spoke_store::record_forwarded_memory(
        &spoke_db,
        "m_retry",
        "op_in_flight_1",
        Some(&prop_id),
        None,
    )
    .await
    .unwrap();
    {
        let mut tx = spoke_db.begin_write().await.unwrap();
        memory_ledger::forget_memory_tx(
            &mut tx,
            "m_retry",
            &["c_r"],
            "2026-12-02T00:00:00.000Z",
            "user_forget",
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    // Retry the `Remember` job on `JobRuntime`: MUST withdraw `prop_id` instead
    // of stopping at `memory_inactive`!
    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(hub_url.to_string()),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();
    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(20));
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        spoke_db.clone(),
        InstanceId::new("spoke-retry-inst").unwrap(),
        Arc::new(StaticToken(Zeroizing::new(client.token.clone()))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();
    let trigger = JobRuntimeSpokeTrigger::new(spoke_db.clone(), Arc::clone(&jobs));
    trigger.on_memory_committed("m_retry").await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state: String = sqlx::query_scalar("SELECT state FROM hub_proposals WHERE id = ?")
                .bind(&prop_id)
                .fetch_one(&hub_pool)
                .await
                .unwrap();
            if state == "rejected" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("retried Remember job for already-forwarded forgotten memory must withdraw proposal");

    jobs.close();
    jobs.drain().await;
    server.abort();
    audit.shutdown().await;

    // 2. Plain 404 (older hub without `DELETE /v1/proposals/{id}`) MUST return
    //    `SpokeError::HttpStatus { status: 404 }`, NOT `SpokeError::NotFound`.
    let old_hub = Router::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let old_server = tokio::spawn(async move {
        let _ = axum::serve(listener, old_hub).await;
    });
    let old_client = SpokeHttpClient::new(
        Url::parse(&format!("http://{addr}")).unwrap(),
        Zeroizing::new("tok".to_owned()),
    )
    .unwrap();
    let err = old_client
        .withdraw_proposal("prop_old")
        .await
        .expect_err("older hub lacking route must return 404 error");
    assert!(
        matches!(err, SpokeError::HttpStatus { status: 404, .. }),
        "plain 404 without structured not_found code must stay HttpStatus(404), got {err:?}"
    );
    old_server.abort();
}

#[tokio::test]
async fn import_readonly_source_file_succeeds_and_stays_writable() {
    let tmp = tempfile::tempdir().unwrap();
    let library_root = tmp.path().join("library");
    let source_path = tmp.path().join("readonly.txt");
    tokio::fs::write(&source_path, b"immutable source bytes")
        .await
        .unwrap();

    // Mark source file read-only and private (mode 0o400 on Unix, READONLY bit on Windows).
    let mut perms = std::fs::metadata(&source_path).unwrap().permissions();
    perms.set_readonly(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o400);
    }
    std::fs::set_permissions(&source_path, perms).unwrap();

    let storage = ContentAddressedStorage::with_root(library_root);
    let blob = storage
        .import_file(&source_path)
        .await
        .expect("importing a read-only source file must succeed");
    assert_eq!(
        tokio::fs::read(&blob.path).await.unwrap(),
        b"immutable source bytes"
    );

    let stored = std::fs::metadata(&blob.path).unwrap().permissions();
    assert!(!stored.readonly(), "the library copy must stay writable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            stored.mode() & 0o777,
            0o600,
            "a private source must not become readable by other accounts"
        );
    }

    // Restore write bit on source so tempdir cleanup succeeds on Windows.
    let mut reset_perms = std::fs::metadata(&source_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    reset_perms.set_readonly(false);
    std::fs::set_permissions(&source_path, reset_perms).unwrap();
}

#[tokio::test]
async fn conversation_move_and_ungranted_space_sensitivity_raise_tombstone_hidden_memories() {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;
    let spoke_cas_dir = tempfile::tempdir().unwrap();
    let spoke_tmp_dir = tempfile::tempdir().unwrap();

    seed_space(&hub_pool, "v_a", "Granted", "personal").await;
    seed_space(&hub_pool, "v_ungranted", "Ungranted", "personal").await;
    seed_space(&hub_pool, "v_restricted", "Restricted", "restricted").await;
    seed_space(&hub_pool, "v_sens", "Sensitive", "sensitive").await;

    // 1. Implicit-space memory in granted `v_a` (will move to ungranted `v_ungranted`).
    seed_memory(
        &hub_pool,
        "c_move_space",
        "v_a",
        "mem_implicit_moved",
        "user_fact",
        "Implicit fact in granted space",
        None,
        None,
        "active",
        "2026-12-21T08:00:00.000Z",
    )
    .await;
    // 2. Personal memory in granted `v_a` (conversation will move to `v_restricted`).
    seed_memory(
        &hub_pool,
        "c_move_personal",
        "v_a",
        "mem_personal_moved",
        "preference",
        "Personal pref before move to restricted",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:00.000Z",
    )
    .await;
    // 3. Personal memory in UNGRANTED `v_ungranted` (space sensitivity will rise to `sensitive`).
    seed_memory(
        &hub_pool,
        "c_ungranted_p",
        "v_ungranted",
        "mem_personal_raised",
        "user_fact",
        "Personal fact in ungranted space",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:00.000Z",
    )
    .await;
    // 4. Personal memory in `v_sens` (`sensitive` > caller's `personal` ceiling):
    //    raising `v_sens` to `restricted` must NOT leak a tombstone to this caller.
    seed_memory(
        &hub_pool,
        "c_sens_p",
        "v_sens",
        "mem_never_visible",
        "user_fact",
        "Sensitive fact caller never saw",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:00.000Z",
    )
    .await;

    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("v_a").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .capabilities(CapabilitySet::single(Capability::Sync))
        .build()
        .unwrap();
    let client = grant_store::create_client(&hub_db, "spoke-privacy", &grant)
        .await
        .unwrap();
    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-privacy").await;
    let spoke_cas = Arc::new(ContentAddressedStorage::with_root(
        spoke_cas_dir.path().to_path_buf(),
    )) as Arc<dyn ContentAddressedStoragePort>;
    let sync = HubPullSyncService::new(spoke_db.clone(), spoke_cas, spoke_tmp_dir.path());

    // Sync 1: spoke pulls the 3 visible memories (not `mem_never_visible`).
    let s1 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(s1.memories_synced, 3);
    let fp1 = s1.last_scope_fingerprint.clone();

    // Mutate hub so all 3 become hidden WITHOUT changing caller's grant or accessible_vaults:
    // A. Move `c_move_space` from granted `v_a` to ungranted `v_ungranted`.
    sqlx::query("UPDATE conversations SET space_id = 'v_ungranted' WHERE id = 'c_move_space'")
        .execute(&hub_pool)
        .await
        .unwrap();
    // B. Move `c_move_personal` from `v_a` (`personal`) to `v_restricted` (`restricted`).
    sqlx::query("UPDATE conversations SET space_id = 'v_restricted' WHERE id = 'c_move_personal'")
        .execute(&hub_pool)
        .await
        .unwrap();
    // C. Raise UNGRANTED `v_ungranted` sensitivity from `personal` to `sensitive`.
    sqlx::query(
        "UPDATE conversation_spaces SET sensitivity = 'sensitive' WHERE id = 'v_ungranted'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    // D. Raise `v_sens` from `sensitive` to `restricted` (caller never saw it).
    sqlx::query("UPDATE conversation_spaces SET sensitivity = 'restricted' WHERE id = 'v_sens'")
        .execute(&hub_pool)
        .await
        .unwrap();

    // Sync 2: incremental sync (fingerprint UNCHANGED!) MUST receive tombstones
    // for all 3 previously visible memories and forget them on the spoke,
    // while NEVER exposing `mem_never_visible`.
    let s2 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(
        s2.last_scope_fingerprint, fp1,
        "accessible_vaults / scope fingerprint stayed unchanged"
    );
    assert_eq!(s2.memories_synced, 0);
    assert_eq!(
        s2.memories_deduped, 3,
        "all 3 hidden memories must arrive as tombstones and reconcile against existing copies"
    );

    // Also verify directly over HTTP that `mem_never_visible` never appears
    // anywhere on this caller's memory sync feed (zero existence leak).
    let http = SpokeHttpClient::new(hub_url, Zeroizing::new(client.token)).unwrap();
    let full_feed = http.fetch_memory_sync_page(None, 100).await.unwrap();
    assert!(
        full_feed
            .items
            .iter()
            .all(|entry| entry.id != "mem_never_visible"),
        "raising a space above caller's ceiling from sensitive->restricted must not leak a tombstone on the feed"
    );

    for remote_id in [
        "mem_implicit_moved",
        "mem_personal_moved",
        "mem_personal_raised",
    ] {
        let forgotten: i64 = sqlx::query_scalar(
            "SELECT a.forgotten FROM conversation_memory_attributes a \
             JOIN hub_pulled_memories p ON p.local_memory_id = a.item_id \
             WHERE p.remote_memory_id = ?",
        )
        .bind(remote_id)
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
        assert_eq!(
            forgotten, 1,
            "{remote_id} must be forgotten on spoke once hidden on hub"
        );
    }

    let leaked: Option<String> = sqlx::query_scalar(
        "SELECT local_memory_id FROM hub_pulled_memories WHERE remote_memory_id = 'mem_never_visible'",
    )
    .fetch_optional(&spoke_pool)
    .await
    .unwrap();
    assert!(
        leaked.is_none(),
        "raising a space above caller's ceiling from sensitive->restricted must not leak a tombstone"
    );

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn sync_seq_updates_do_not_invalidate_search_scope_generation() {
    let (hub_pool, _hub_db) = test_db().await;
    let cas_dir = tempfile::tempdir().unwrap();
    seed_space(&hub_pool, "v_s1", "S1", "personal").await;
    seed_space(&hub_pool, "v_s2", "S2", "personal").await;
    let _ = seed_doc(
        &hub_pool,
        cas_dir.path(),
        "doc_s1",
        "s1.txt",
        b"doc body",
        Some("v_s1"),
        "2026-12-21T08:00:00.000Z",
    )
    .await;

    let (gen_before, seq_before): (i64, i64) =
        sqlx::query_as("SELECT generation, sync_seq FROM hub_scope_state WHERE id = 1")
            .fetch_one(&hub_pool)
            .await
            .unwrap();

    // Non-scope-filter mutations: memory insert/update, doc status update, conv move.
    seed_memory(
        &hub_pool,
        "c_s1",
        "v_s1",
        "m_s1",
        "user_fact",
        "Memory write",
        Some("space"),
        Some("v_s1"),
        "active",
        "2026-12-21T08:01:00.000Z",
    )
    .await;
    sqlx::query("UPDATE documents SET status = 'processing' WHERE id = 'doc_s1'")
        .execute(&hub_pool)
        .await
        .unwrap();
    sqlx::query("UPDATE conversations SET space_id = 'v_s2' WHERE id = 'c_s1'")
        .execute(&hub_pool)
        .await
        .unwrap();

    let (gen_after, seq_after): (i64, i64) =
        sqlx::query_as("SELECT generation, sync_seq FROM hub_scope_state WHERE id = 1")
            .fetch_one(&hub_pool)
            .await
            .unwrap();
    assert_eq!(
        gen_after, gen_before,
        "memory writes, doc status changes, and conv moves must NOT invalidate search scope cache"
    );
    assert!(
        seq_after > seq_before,
        "sync_seq must advance independently of search scope generation"
    );

    // An actual document-scope change (space sensitivity) MUST still bump `generation`.
    sqlx::query("UPDATE conversation_spaces SET sensitivity = 'sensitive' WHERE id = 'v_s1'")
        .execute(&hub_pool)
        .await
        .unwrap();
    let gen_after_scope: i64 =
        sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
            .fetch_one(&hub_pool)
            .await
            .unwrap();
    assert!(
        gen_after_scope > gen_after,
        "space sensitivity change must still invalidate search scope generation"
    );
}

#[tokio::test]
async fn deleting_item_or_conv_after_sensitivity_raise_preserves_tombstone_for_personal_spoke() {
    let (hub_pool, hub_db) = test_db().await;
    let (spoke_pool, spoke_db) = test_db().await;
    let spoke_cas_dir = tempfile::tempdir().unwrap();
    let spoke_tmp_dir = tempfile::tempdir().unwrap();

    seed_space(&hub_pool, "v_priv", "Initially Personal", "personal").await;
    seed_space(&hub_pool, "v_sens", "Always Sensitive", "sensitive").await;

    seed_memory(
        &hub_pool,
        "c_item_del",
        "v_priv",
        "m_item_del",
        "user_fact",
        "Personal fact deleted directly after sensitivity raise",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:00.000Z",
    )
    .await;
    seed_memory(
        &hub_pool,
        "c_conv_del",
        "v_priv",
        "m_conv_del",
        "preference",
        "Personal pref deleted via conversation delete after sensitivity raise",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:01.000Z",
    )
    .await;
    seed_memory(
        &hub_pool,
        "c_sens_del",
        "v_sens",
        "m_sens_never_visible",
        "user_fact",
        "Sensitive fact never visible to personal spoke",
        Some("personal"),
        None,
        "active",
        "2026-12-21T08:00:02.000Z",
    )
    .await;

    let grant = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .capabilities(CapabilitySet::single(Capability::Sync))
        .build()
        .unwrap();
    let client = grant_store::create_client(&hub_db, "spoke-tombstone-sens", &grant)
        .await
        .unwrap();
    let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-tombstone-sens").await;
    let spoke_cas = Arc::new(ContentAddressedStorage::with_root(
        spoke_cas_dir.path().to_path_buf(),
    )) as Arc<dyn ContentAddressedStoragePort>;
    let sync = HubPullSyncService::new(spoke_db.clone(), spoke_cas, spoke_tmp_dir.path());

    // Sync 1: spoke with `personal` ceiling pulls the two personal memories.
    let s1 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();
    assert_eq!(s1.memories_synced, 2);

    // Raise space sensitivity `personal -> restricted` (and `sensitive -> restricted`),
    // then hard-delete the item and conversation before the spoke syncs again.
    sqlx::query("UPDATE conversation_spaces SET sensitivity = 'restricted' WHERE id = 'v_priv'")
        .execute(&hub_pool)
        .await
        .unwrap();
    sqlx::query("UPDATE conversation_spaces SET sensitivity = 'restricted' WHERE id = 'v_sens'")
        .execute(&hub_pool)
        .await
        .unwrap();

    sqlx::query("DELETE FROM conversation_memory_items WHERE id = 'm_item_del'")
        .execute(&hub_pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM conversations WHERE id = 'c_conv_del'")
        .execute(&hub_pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM conversation_memory_items WHERE id = 'm_sens_never_visible'")
        .execute(&hub_pool)
        .await
        .unwrap();

    // BEFORE DELETE triggers must preserve the pre-raise `source_sensitivity`.
    for (item_id, expected_sens) in [
        ("m_item_del", "personal"),
        ("m_conv_del", "personal"),
        ("m_sens_never_visible", "sensitive"),
    ] {
        let sens: Option<String> = sqlx::query_scalar(
            "SELECT source_sensitivity FROM hub_memory_tombstones \
             WHERE item_id = ? AND scope_kind = 'personal' AND scope_key = ''",
        )
        .bind(item_id)
        .fetch_one(&hub_pool)
        .await
        .unwrap();
        assert_eq!(
            sens.as_deref(),
            Some(expected_sens),
            "BEFORE DELETE trigger clobbered source_sensitivity for {item_id}"
        );
    }

    // Sync 2: spoke with `personal` ceiling MUST still receive both tombstones
    // and forget both memories, while never seeing `m_sens_never_visible`.
    let _s2 = sync
        .run_pull_sync(hub_url.clone(), Zeroizing::new(client.token.clone()), false)
        .await
        .unwrap();

    for remote_id in ["m_item_del", "m_conv_del"] {
        let forgotten: i64 = sqlx::query_scalar(
            "SELECT a.forgotten FROM conversation_memory_attributes a \
             JOIN hub_pulled_memories p ON p.local_memory_id = a.item_id \
             WHERE p.remote_memory_id = ?",
        )
        .bind(remote_id)
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
        assert_eq!(
            forgotten, 1,
            "{remote_id} must be forgotten on personal-ceiling spoke after raise+delete"
        );
    }

    let http = SpokeHttpClient::new(hub_url, Zeroizing::new(client.token)).unwrap();
    let feed = http.fetch_memory_sync_page(None, 100).await.unwrap();
    assert!(
        feed.items
            .iter()
            .all(|entry| entry.id != "m_sens_never_visible"),
        "sensitive->restricted+delete must still never leak to a personal-ceiling spoke"
    );

    server.abort();
    audit.shutdown().await;
}
