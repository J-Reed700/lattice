//! End-to-end two-database loopback tests for Memory Hub P3.5:
//! - Scope isolation (`personal`/`sensitive` sync; `restricted` & chat attachments excluded)
//! - Existing local doc dedup by `sha256` (zero re-download, memberships reconciled)
//! - Strict idempotency across 3 full replays (0 duplicates across documents,
//!   memberships, memory items, and `hub_pulled_memories`)
//! - Remote memory update applied in place (preserving digest-verified `memoryNote` evidence)
//! - Interrupted sync preserves cursors & keeps `role = 'spoke'`; resume with
//!   `disconnect = true` finishes cleanly and flips `role = 'hub', memory_forwarding = 'off'`
//! - Monotonic sensitivity (local `restricted` space never downgraded to `personal`)
//! - Write-only spoke (`read_ceiling: None`) gets 403 and stays `role = 'spoke'`
//! - Durable `hub.pull_sync` job round-trip on `JobRuntime`

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_reader::CasBlobReader;
use crate::features::hub::manifest_adapter::SqlDocumentManifest;
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_sync_feed::SqlMemorySyncFeed;
use crate::features::hub::pull_sync::{
    HubPullSyncJobHandler, HubPullSyncService, PullSyncJobPayload,
};
use crate::features::hub::repository::{grant_store, pull_sync_store, spoke_store};
use crate::features::hub::source_reader::HubSourceReader;
use crate::features::hub::uplink::SpokeTokenProvider;
use crate::infrastructure::storage::content_addressed_storage::ContentAddressedStorage;
use async_trait::async_trait;
use lattice_core::application::ports::ContentAddressedStoragePort;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus, NewJob};
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    ClientId, Grant, GrantableSensitivity, InstanceId, PassageQuery, SearchPage, Sensitivity,
    VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{AuditLog, BlobReader, DocumentManifest, MemorySyncFeed, PassageSearch};
use lattice_hub::{Hub, HubSettings, ReadPorts, SyncPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::path::Path;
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
    ) -> lattice_hub::domain::HubResult<SearchPage<lattice_hub::domain::Passage>> {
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

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

async fn db() -> (Database, SqlitePool) {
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

async fn insert_doc_with_file(
    pool: &SqlitePool,
    dir: &Path,
    doc_id: &str,
    file_name: &str,
    bytes: &[u8],
    space_id: &str,
    owner_conv_id: Option<&str>,
    created_at: &str,
) -> String {
    let file_path = dir.join(format!("{doc_id}_{file_name}"));
    std::fs::write(&file_path, bytes).unwrap();
    let checksum = sha256_hex(bytes);
    sqlx::query(
        "INSERT INTO documents \
            (id, file_path, file_name, mime_type, size_bytes, modified_at, \
             checksum, source_type, created_at, updated_at, owner_conversation_id) \
         VALUES (?, ?, ?, 'text/plain', ?, ?, ?, 'local', ?, ?, ?)",
    )
    .bind(doc_id)
    .bind(file_path.to_string_lossy().into_owned())
    .bind(file_name)
    .bind(bytes.len() as i64)
    .bind(created_at)
    .bind(&checksum)
    .bind(created_at)
    .bind(created_at)
    .bind(owner_conv_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)")
        .bind(doc_id)
        .bind(space_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO document_provenance (document_id, instance_id, client_id, trust, observed_at) \
         VALUES (?, 'hub-main', NULL, 'owner', ?)",
    )
    .bind(doc_id)
    .bind(created_at)
    .execute(pool)
    .await
    .unwrap();
    checksum
}

async fn insert_memory(
    pool: &SqlitePool,
    conv_id: &str,
    space_id: &str,
    mem_id: &str,
    kind: &str,
    label: &str,
    scope_kind: &str,
    scope_key: Option<&str>,
    created_at: &str,
) {
    sqlx::query(
        "INSERT OR IGNORE INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Hub Conv', ?, ?, ?)",
    )
    .bind(conv_id)
    .bind(space_id)
    .bind(created_at)
    .bind(created_at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT OR IGNORE INTO conversation_memory_state \
            (conversation_id, memory_revision, validity, schema_version) \
         VALUES (?, 0, 'ready', 1)",
    )
    .bind(conv_id)
    .execute(pool)
    .await
    .unwrap();
    let seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(created_at_sequence), 0) + 1 FROM conversation_memory_items WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(mem_id)
    .bind(conv_id)
    .bind(kind)
    .bind(label)
    .bind(seq)
    .bind(seq)
    .bind(created_at)
    .bind(created_at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key) \
         VALUES (?, ?, ?)",
    )
    .bind(mem_id)
    .bind(scope_kind)
    .bind(scope_key)
    .execute(pool)
    .await
    .unwrap();
}

pub(super) async fn register_client(
    database: &Database,
    name: &str,
    grant: &Grant,
) -> (ClientId, String) {
    let created = grant_store::create_client(database, name, grant)
        .await
        .unwrap();
    (created.id, created.token)
}

pub(super) fn build_pull_hub(
    database: Database,
    instance_id: InstanceId,
) -> (Hub, BatchedAuditLog) {
    let audit = BatchedAuditLog::start(database.clone());
    let manifest: Arc<dyn DocumentManifest> = Arc::new(SqlDocumentManifest::new(
        database.clone(),
        Sensitivity::Personal,
        instance_id.clone(),
    ));
    let memory_feed: Arc<dyn MemorySyncFeed> = Arc::new(SqlMemorySyncFeed::new(database.clone()));
    let blob_reader: Arc<dyn BlobReader> =
        Arc::new(CasBlobReader::new(database.clone(), Sensitivity::Personal));
    let hub = Hub::builder(
        instance_id.clone(),
        ReadPorts {
            search: Arc::new(EmptyPassageSearch),
            reader: Arc::new(HubSourceReader::new(
                database.clone(),
                Sensitivity::Personal,
                instance_id.clone(),
            )),
            recall: Arc::new(HubMemoryRecall::new(database, instance_id)),
        },
        Arc::new(audit.clone()) as Arc<dyn AuditLog>,
    )
    .settings(HubSettings::default())
    .with_sync(SyncPorts {
        manifest,
        memory_feed,
        blobs: blob_reader,
    })
    .build();
    (hub, audit)
}

#[tokio::test]
async fn pull_sync_is_scoped_deduplicated_idempotent_and_safe_to_disconnect() {
    let hub_files = tempfile::tempdir().unwrap();
    let spoke_dir = tempfile::tempdir().unwrap();

    // Hub DB with personal, sensitive, restricted docs, a chat attachment, and memories.
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_personal", "Personal", "personal").await;
    insert_space(&hub_pool, "sp_sens", "Medical", "sensitive").await;
    insert_space(&hub_pool, "sp_restr", "VaultX", "restricted").await;

    let _sha_personal = insert_doc_with_file(
        &hub_pool,
        hub_files.path(),
        "doc_p",
        "notes.txt",
        b"personal hub document",
        "sp_personal",
        None,
        "2026-12-01T01:00:00Z",
    )
    .await;
    let sha_dedup = insert_doc_with_file(
        &hub_pool,
        hub_files.path(),
        "doc_s",
        "lab.txt",
        b"already exists locally",
        "sp_sens",
        None,
        "2026-12-01T02:00:00Z",
    )
    .await;
    let _sha_restr = insert_doc_with_file(
        &hub_pool,
        hub_files.path(),
        "doc_r",
        "secret.txt",
        b"must never leak",
        "sp_restr",
        None,
        "2026-12-01T03:00:00Z",
    )
    .await;
    let _sha_chat = insert_doc_with_file(
        &hub_pool,
        hub_files.path(),
        "doc_chat",
        "chat.txt",
        b"chat attachment",
        "sp_personal",
        Some("conv_priv"),
        "2026-12-01T04:00:00Z",
    )
    .await;

    insert_memory(
        &hub_pool,
        "hc_p",
        "sp_personal",
        "mem_p",
        "preference",
        "Prefers Rust",
        "personal",
        None,
        "2026-12-01T01:00:00Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "hc_s",
        "sp_sens",
        "mem_s",
        "decision",
        "Keep TLS pinned",
        "space",
        Some("sp_sens"),
        "2026-12-01T02:00:00Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "hc_r",
        "sp_restr",
        "mem_r",
        "decision",
        "Restricted secret memory",
        "space",
        Some("sp_restr"),
        "2026-12-01T03:00:00Z",
    )
    .await;

    // Also add a memory-only space on the hub (no documents referencing it)
    // to verify fail-closed creation as `sensitive`.
    insert_space(&hub_pool, "sp_mem_only", "MemOnly", "sensitive").await;
    insert_memory(
        &hub_pool,
        "hc_mo",
        "sp_mem_only",
        "mem_mo",
        "decision",
        "Memory-only sensitive fact",
        "space",
        Some("sp_mem_only"),
        "2026-12-01T02:30:00Z",
    )
    .await;

    let sync_grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::SENSITIVE,
        VaultSelector::all(),
    );
    let (_reader_id, reader_token) = register_client(&hub_db, "mac-pull", &sync_grant).await;

    let write_only_grant = Grant::spoke_write_only(VaultSelector::all());
    let (_wo_id, wo_token) = register_client(&hub_db, "write-only", &write_only_grant).await;

    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-main").unwrap());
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

    // Spoke DB configured as spoke with ProposeToHub forwarding AND:
    // - pre-existing doc matching `sha_dedup` (must dedup with 0 download!)
    // - local space `sp_personal` already marked `restricted` (must NEVER downgrade!)
    // - local space with colliding name `"Medical"` and DIFFERENT id (must disambiguate!)
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_personal", "Local Personal", "restricted").await;
    insert_space(&spoke_pool, "sp_local_med", "Medical", "personal").await;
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
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES ('local_existing', '/local/lab.txt', 'lab.txt', 22, '2026-12-01T00:00:00Z', ?, NULL)",
    )
    .bind(&sha_dedup)
    .execute(&spoke_pool)
    .await
    .unwrap();

    let cas = Arc::new(ContentAddressedStorage::with_root(
        spoke_dir.path().join("cas"),
    )) as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(spoke_db.clone(), cas, spoke_dir.path());

    // 1. Write-only spoke fails with 403 and leaves role = 'spoke'.
    let wo_err = service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(wo_token), true)
        .await;
    assert!(wo_err.is_err());
    let settings_after_err = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings_after_err.role, spoke_store::SpokeRole::Spoke);
    assert_eq!(
        settings_after_err.memory_forwarding,
        spoke_store::MemoryForwarding::ProposeToHub
    );

    // 2. First authorized pull sync (staying connected).
    let run1 = service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(reader_token.clone()), false)
        .await
        .unwrap();
    assert_eq!(run1.state, "completed");
    assert_eq!(run1.docs_synced, 1); // doc_p downloaded
    assert_eq!(run1.docs_deduped, 1); // doc_s deduped
    assert_eq!(run1.memories_synced, 3); // mem_p + mem_s + mem_mo
    assert_eq!(run1.memories_deduped, 0);
    // Retrying with `disconnect = false` after a failed `disconnect = true` run must NOT disconnect.
    let settings_after_run1 = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings_after_run1.role, spoke_store::SpokeRole::Spoke);
    assert_eq!(
        settings_after_run1.memory_forwarding,
        spoke_store::MemoryForwarding::ProposeToHub
    );

    // Restricted doc/memory and chat attachment MUST NOT exist locally.
    let doc_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(doc_count, 2);
    let mem_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_items")
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(mem_count, 3);
    // Memory-only space created fail-closed as `sensitive` (never `personal`).
    let mem_only_sens: String =
        sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = 'sp_mem_only'")
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(mem_only_sens, "sensitive");
    // Colliding `"Medical"` space kept separate from local `"sp_local_med"`.
    let med_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_spaces WHERE id IN ('sp_sens', 'sp_local_med')",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(med_count, 2);
    let sens_leaked: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_items WHERE label LIKE '%Restricted%'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(sens_leaked, 0);

    // Monotonic sensitivity: local `sp_personal` stayed `restricted`!
    let local_sens: String =
        sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = 'sp_personal'")
            .fetch_one(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(local_sens, "restricted");

    // 3. Revise remote memory on hub (advancing `updated_at`) and replay incremental pull sync -> 0 duplicates + in-place update!
    sqlx::query(
        "UPDATE conversation_memory_items \
         SET label = 'Prefers Rust 2021+', updated_at = '2026-12-10T00:00:00Z' \
         WHERE id = 'mem_p'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    let run2 = service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(reader_token.clone()), false)
        .await
        .unwrap();
    assert_eq!(run2.docs_synced, 0);
    assert_eq!(run2.docs_deduped, 0);
    assert_eq!(run2.memories_synced, 0);
    assert_eq!(run2.memories_deduped, 1);

    let updated_label: String = sqlx::query_scalar(
        "SELECT i.label FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         WHERE p.remote_memory_id = 'mem_p'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(updated_label, "Prefers Rust 2021+");

    // Verify synthetic memoryNote message content matches updated label (evidence-first invariant).
    let note_content: String = sqlx::query_scalar(
        "SELECT m.content FROM hub_pulled_memories p \
         JOIN conversation_memory_evidence e ON e.item_id = p.local_memory_id AND e.ordinal = 0 \
         JOIN conversation_messages m ON m.id = e.message_id \
         WHERE p.remote_memory_id = 'mem_p'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(note_content, "Prefers Rust 2021+");

    // 4. Third replay with `disconnect = true` leaves exact counts AND flips role -> hub, forwarding -> off.
    let run3 = service
        .run_pull_sync(hub_url, Zeroizing::new(reader_token), true)
        .await
        .unwrap();
    assert_eq!(run3.state, "completed");
    assert!(run3.disconnect_on_complete);
    let doc_count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents")
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
    let mem_count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_items")
        .fetch_one(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(doc_count_after, 2);
    assert_eq!(mem_count_after, 3);

    let final_settings = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(final_settings.role, spoke_store::SpokeRole::Hub);
    assert_eq!(
        final_settings.memory_forwarding,
        spoke_store::MemoryForwarding::Off
    );

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn durable_pull_sync_job_runs_on_job_runtime_and_disconnects() {
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_job", "Job", "personal").await;
    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let (_cid, token) = register_client(&hub_db, "job-pull", &grant).await;

    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-job").unwrap());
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

    let (spoke_db, _spoke_pool) = db().await;
    let temp = tempfile::tempdir().unwrap();
    let token_file = crate::features::hub::spoke_token::write_new(temp.path(), &token).unwrap();
    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(format!("http://{addr}")),
            credential_ref: Some(token_file.display().to_string()),
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();

    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(50));
    let handler = Arc::new(HubPullSyncJobHandler::new(
        spoke_db.clone(),
        cas,
        temp.path().to_path_buf(),
        Arc::new(StaticToken(Zeroizing::new(token))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();

    let submit = |operation: &'static str, hub_url: Option<String>| {
        let payload = serde_json::to_value(PullSyncJobPayload {
            hub_url,
            disconnect: true,
        })
        .unwrap();
        let (jobs, kind) = (Arc::clone(&jobs), reg.kind.clone());
        async move {
            jobs.submit(&NewJob {
                kind,
                subject_id: Some("pull-sync".into()),
                operation_id: operation.into(),
                payload_hash: sha256_hex(payload.to_string().as_bytes()),
                requested: payload,
                progress_total: 1,
                message: "Pulling hub data".into(),
            })
            .await
            .unwrap()
        }
    };

    // Queued for a Hub that is no longer the saved one: this Hub's token stays
    // home, and this connection is not the one the user asked to end.
    let stale = submit("stale", Some("http://127.0.0.1:1".into())).await;
    let mut refused = false;
    for _ in 0..100 {
        if jobs.store().get(&stale.id).await.unwrap().status == JobStatus::Failed {
            refused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(refused, "a sync queued for another Hub must fail");
    let settings = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings.role, spoke_store::SpokeRole::Spoke);
    assert!(token_file.exists());

    let rec = submit("current", Some(format!("http://{addr}/"))).await;

    let mut finished = false;
    for _ in 0..100 {
        let status = jobs.store().get(&rec.id).await.unwrap();
        if status.status == JobStatus::Completed {
            finished = true;
            break;
        }
        assert_ne!(status.status, JobStatus::Failed, "job failed: {status:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(finished, "hub.pull_sync job did not complete in time");

    let state = pull_sync_store::load_sync_state(&spoke_db).await.unwrap();
    assert_eq!(state.state, "completed");
    assert!(state.docs_complete && state.memories_complete);
    let settings = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings.role, spoke_store::SpokeRole::Hub);
    assert_eq!(
        settings.memory_forwarding,
        spoke_store::MemoryForwarding::Off
    );
    assert_eq!(settings.credential_ref, None);
    assert!(
        !token_file.exists(),
        "a disconnected Hub's token is removed"
    );

    jobs.close();
    jobs.drain().await;
    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn resumed_disconnect_repulls_documents_and_memories_added_after_failure() {
    let temp = tempfile::tempdir().unwrap();
    let hub_files = temp.path().join("hub_files");
    std::fs::create_dir_all(&hub_files).unwrap();

    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    insert_doc_with_file(
        &hub_pool,
        &hub_files,
        "doc_1",
        "first.txt",
        b"first document",
        "sp_work",
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;

    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let (_cid, token) = register_client(&hub_db, "resume-disconnect", &grant).await;
    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-resume").unwrap());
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

    // Seed a failed prior sync that had finished BOTH phases before failing.
    let hub_url_str = hub_url.as_str().trim_end_matches('/');
    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET hub_url = ?, hub_instance_id = 'hub-resume', state = 'failed', \
             doc_cursor = 'stale-doc-cursor', docs_complete = 1, \
             memory_cursor = 'stale-mem-cursor', memories_complete = 1, \
             last_error = 'simulated failure' \
         WHERE id = 1",
    )
    .bind(hub_url_str)
    .execute(&spoke_pool)
    .await
    .unwrap();

    // Add both a document and a memory on the hub AFTER the earlier failed attempt.
    insert_doc_with_file(
        &hub_pool,
        &hub_files,
        "doc_2",
        "second.txt",
        b"second document added while failed",
        "sp_work",
        None,
        "2026-12-02T00:00:00Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "hub_c_after",
        "sp_work",
        "mem_after",
        "user_fact",
        "Added while failed",
        "personal",
        None,
        "2026-12-02T00:00:00Z",
    )
    .await;

    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(spoke_db.clone(), cas, temp.path());
    let final_state = service
        .run_pull_sync(hub_url, Zeroizing::new(token), true)
        .await
        .unwrap();
    assert_eq!(final_state.state, "completed");
    assert!(final_state.disconnect_on_complete);

    let pulled_names: Vec<String> =
        sqlx::query_scalar("SELECT file_name FROM documents ORDER BY file_name ASC")
            .fetch_all(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(pulled_names, vec!["first.txt", "second.txt"]);

    let pulled_memories: Vec<String> =
        sqlx::query_scalar("SELECT label FROM conversation_memory_items")
            .fetch_all(&spoke_pool)
            .await
            .unwrap();
    assert_eq!(pulled_memories, vec!["Added while failed"]);

    let settings = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings.role, spoke_store::SpokeRole::Hub);

    server.abort();
    audit.shutdown().await;
}

/// One damaged row must cost only itself: the rest of the page still arrives,
/// and the machine does not disconnect from the only place that holds the row.
#[tokio::test]
async fn a_damaged_hub_row_is_left_behind_without_failing_the_pull_or_disconnecting() {
    let temp = tempfile::tempdir().unwrap();
    let hub_files = temp.path().join("hub_files");
    std::fs::create_dir_all(&hub_files).unwrap();
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    let day = "2026-12-01T00:00:00Z";
    for (id, name) in [
        ("doc_1", "bad.txt"),
        ("doc_2", "good.txt"),
        ("doc_3", "forged.txt"),
    ] {
        insert_doc_with_file(
            &hub_pool,
            &hub_files,
            id,
            name,
            name.as_bytes(),
            "sp_work",
            None,
            day,
        )
        .await;
    }
    for (id, label) in [("mem_1", "Bad fact"), ("mem_2", "Good fact")] {
        insert_memory(
            &hub_pool,
            "hub_conv",
            "sp_work",
            id,
            "user_fact",
            label,
            "personal",
            None,
            day,
        )
        .await;
    }
    for damage in [
        "UPDATE documents SET created_at = 'not a date' WHERE id = 'doc_1'",
        "UPDATE document_provenance SET observed_at = 'not a date' WHERE document_id = 'doc_3'",
        "UPDATE conversation_memory_items SET created_at = 'not a date' WHERE id = 'mem_1'",
    ] {
        sqlx::query(damage).execute(&hub_pool).await.unwrap();
    }

    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let (_cid, token) = register_client(&hub_db, "damaged-rows", &grant).await;
    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-damaged").unwrap());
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
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(spoke_db.clone(), cas, temp.path());

    let refused = service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(token.clone()), true)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("3 damaged item(s)"), "{refused}");

    let documents: Vec<String> = sqlx::query_scalar("SELECT file_name FROM documents")
        .fetch_all(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(documents, ["good.txt"]);
    let memories: Vec<String> = sqlx::query_scalar("SELECT label FROM conversation_memory_items")
        .fetch_all(&spoke_pool)
        .await
        .unwrap();
    assert_eq!(memories, ["Good fact"]);
    let settings = spoke_store::load_spoke_settings(&spoke_db).await.unwrap();
    assert_eq!(settings.role, spoke_store::SpokeRole::Spoke);

    // Staying connected, the same hub is an ordinary successful sync.
    let state = service
        .run_pull_sync(hub_url, Zeroizing::new(token), false)
        .await
        .unwrap();
    assert_eq!(state.state, "completed");

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn sync_capability_is_distinct_from_read_grant() {
    let temp = tempfile::tempdir().unwrap();
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;

    // Plain read/recall token WITHOUT Capability::Sync must get 403 on /v1/sync/*.
    let read_only = Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL);
    let (_cid, ro_token) = register_client(&hub_db, "ro-no-sync", &read_only).await;
    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-sync-cap").unwrap());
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

    let (spoke_db, _) = db().await;
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(spoke_db, cas, temp.path());
    let err = service
        .run_pull_sync(hub_url, Zeroizing::new(ro_token), true)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("403"), "unexpected err: {err}");

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn pull_sync_correlates_by_origin_op_preserves_verified_at_and_applies_tombstones_and_reactivation(
) {
    let temp = tempfile::tempdir().unwrap();
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &hub_pool,
        "hub_c1",
        "sp_work",
        "remote_fwd",
        "preference",
        "Prefer concise diffs",
        "personal",
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    let grant = Grant::spoke_sync(
        VaultSelector::all(),
        GrantableSensitivity::PERSONAL,
        VaultSelector::all(),
    );
    let (cid, token) = register_client(&hub_db, "sync-4bugs", &grant).await;
    sqlx::query(
        "INSERT INTO hub_memory_origins (item_id, client_id, operation_id, created_at) \
         VALUES ('remote_fwd', ?, 'op_fwd_1', '2026-12-01T00:00:00Z')",
    )
    .bind(cid.as_str())
    .execute(&hub_pool)
    .await
    .unwrap();
    // Unrelated remote memory with identical statement text (NO origin_operation_id):
    // must NEVER hijack `local_orig`!
    insert_memory(
        &hub_pool,
        "hub_c1",
        "sp_work",
        "remote_unrelated_same_text",
        "preference",
        "Prefer concise diffs",
        "personal",
        None,
        "2026-12-01T01:00:00Z",
    )
    .await;
    insert_memory(
        &hub_pool,
        "hub_c1",
        "sp_work",
        "remote_tomb",
        "user_fact",
        "Temporary note",
        "space",
        Some("sp_work"),
        "2026-12-02T00:00:00Z",
    )
    .await;

    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-4b").unwrap());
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

    // Seed local forwarded memory WITH a non-null `verified_at`.
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_work", "Work", "personal").await;
    insert_memory(
        &spoke_pool,
        "spoke_c1",
        "sp_work",
        "local_orig",
        "preference",
        "Prefer concise diffs",
        "personal",
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    sqlx::query(
        "UPDATE conversation_memory_attributes SET verified_at = '2026-12-01T05:00:00Z' \
         WHERE item_id = 'local_orig'",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    spoke_store::record_forwarded_memory(&spoke_db, "local_orig", "op_fwd_1", None, None)
        .await
        .unwrap();

    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(spoke_db.clone(), cas, temp.path());

    // Run 1: `remote_fwd` correlates to `local_orig` (deduped) and preserves `verified_at`;
    // `remote_unrelated_same_text` and `remote_tomb` are inserted as distinct rows!
    let run1 = service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(token.clone()), false)
        .await
        .unwrap();
    assert_eq!(run1.memories_deduped, 1);
    assert_eq!(run1.memories_synced, 2);

    let local_verified: Option<String> = sqlx::query_scalar(
        "SELECT verified_at FROM conversation_memory_attributes WHERE item_id = 'local_orig'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(local_verified.as_deref(), Some("2026-12-01T05:00:00Z"));

    // Run 2: Explicitly forget `remote_tomb` on hub -> local item receives canonical forget!
    // Meanwhile seed an extra local pulled link whose remote ID is absent from the feed:
    // absence MUST NOT delete it (Bug 4b).
    insert_memory(
        &spoke_pool,
        "spoke_c1",
        "sp_work",
        "local_absent_ok",
        "user_fact",
        "Out of narrowed scope",
        "space",
        Some("sp_work"),
        "2026-12-03T00:00:00Z",
    )
    .await;
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, \
             remote_scope_kind, remote_vault_id) \
         VALUES ('hub-4b', 'remote_absent', 'local_absent_ok', '2026-12-03T00:00:00Z', \
                 'space', 'sp_work')",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE conversation_memory_items SET state = 'resolved', updated_at = '2026-12-04T00:00:00Z' \
         WHERE id = 'remote_tomb'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE conversation_memory_attributes SET forgotten = 1, scope_kind = 'conversation', scope_key = NULL \
         WHERE item_id = 'remote_tomb'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO hub_memory_tombstones (item_id, scope_kind, scope_key, tombstoned_at) \
         VALUES ('remote_tomb', 'space', 'sp_work', '2026-12-04T00:00:00Z')",
    )
    .execute(&hub_pool)
    .await
    .unwrap();

    service
        .run_pull_sync(hub_url.clone(), Zeroizing::new(token.clone()), false)
        .await
        .unwrap();

    // Absent item stays active!
    let absent_state: String = sqlx::query_scalar(
        "SELECT state FROM conversation_memory_items WHERE id = 'local_absent_ok'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(absent_state, "active");

    // Explicit tombstone forgotten via canonical forget_memory_tx!
    let (tomb_id, tomb_state, tomb_forgotten): (String, String, i64) = sqlx::query_as(
        "SELECT i.id, i.state, COALESCE(a.forgotten, 0) \
         FROM hub_pulled_memories p \
         JOIN conversation_memory_items i ON i.id = p.local_memory_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE p.remote_memory_id = 'remote_tomb'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(tomb_state, "resolved");
    assert_eq!(tomb_forgotten, 1);

    // Run 3: Reactivate `remote_tomb` on hub -> local item is restored to `active` / `forgotten = 0`!
    sqlx::query(
        "UPDATE conversation_memory_items SET state = 'active', updated_at = '2026-12-05T00:00:00Z' \
         WHERE id = 'remote_tomb'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE conversation_memory_attributes SET forgotten = 0, scope_kind = 'space', scope_key = 'sp_work' \
         WHERE item_id = 'remote_tomb'",
    )
    .execute(&hub_pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM hub_memory_tombstones WHERE item_id = 'remote_tomb'")
        .execute(&hub_pool)
        .await
        .unwrap();

    service
        .run_pull_sync(hub_url, Zeroizing::new(token), false)
        .await
        .unwrap();

    let (reactivated_state, reactivated_forgotten): (String, i64) = sqlx::query_as(
        "SELECT i.state, COALESCE(a.forgotten, 0) \
         FROM conversation_memory_items i \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ?",
    )
    .bind(&tomb_id)
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(reactivated_state, "active");
    assert_eq!(reactivated_forgotten, 0);

    server.abort();
    audit.shutdown().await;
}
