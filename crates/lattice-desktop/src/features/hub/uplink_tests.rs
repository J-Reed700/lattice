//! Integration tests for Memory Hub P2 (staged blob store, TTL sweep, CAS
//! adoption, `HEAD` cross-vault isolation, end-to-end spoke -> hub HTTP uplink,
//! and durable `hub.uplink` job round-trip on `JobRuntime`).

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_staging::{
    sweep_expired_staged_blobs, BlobStagingConfig, FsBlobStaging,
};
use crate::features::hub::ingestor::{AdoptedDocumentIndexer, CasHubIngestor};
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::repository::{grant_store, spoke_store, staging_store};
use crate::features::hub::source_reader::HubSourceReader;
use crate::features::hub::spoke_client::SpokeHttpClient;
use crate::features::hub::uplink::{
    read_token_file, HubUplinkJobHandler, HubUplinkService, SpokeTokenProvider,
};
use crate::infrastructure::storage::content_addressed_storage::ContentAddressedStorage;
use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use lattice_core::application::ports::ContentAddressedStoragePort;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus};
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    BlobPresence, Capability, CapabilitySet, ClientId, ContentDigest, Denied, Grant, HubError,
    ImportFilename, ImportMeta, ImportRequest, InstanceId, PassageQuery, Principal, SearchPage,
    Sensitivity, VaultId, VaultSelector,
};
use lattice_hub::policy::{EffectiveScope, Import, Policy, WriteTarget};
use lattice_hub::ports::{AuditLog, BlobStaging, GrantStore, Ingestor, PassageSearch};
use lattice_hub::{Hub, HubSettings, ReadPorts, UplinkPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::io::Cursor as StdCursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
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

struct RecordingIndexer {
    called: AtomicBool,
}

#[async_trait]
impl AdoptedDocumentIndexer for RecordingIndexer {
    async fn queue_indexing(
        &self,
        _document_id: &str,
        _library_path: &Path,
        _target_vault: Option<&str>,
    ) -> bool {
        self.called.store(true, Ordering::SeqCst);
        true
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

fn sha256_digest(bytes: &[u8]) -> ContentDigest {
    let hash: [u8; 32] = Sha256::digest(bytes).into();
    ContentDigest::from_bytes(hash)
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

async fn register_spoke(
    database: &Database,
    name: &str,
    write_vaults: VaultSelector,
) -> (ClientId, String) {
    let grant = Grant::builder()
        .write_vaults(write_vaults)
        .capabilities(CapabilitySet::single(Capability::Import))
        .build()
        .unwrap();
    let created = grant_store::create_client(database, name, &grant)
        .await
        .unwrap();
    (created.id, created.token)
}

fn count_part_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                count_part_files(&path)
            } else {
                usize::from(path.extension().and_then(|s| s.to_str()) == Some("part"))
            }
        })
        .sum()
}

fn build_hub(
    database: Database,
    cas_root: &Path,
    staging_config: BlobStagingConfig,
    indexer: Option<Arc<dyn AdoptedDocumentIndexer>>,
) -> (
    Hub,
    FsBlobStaging,
    BatchedAuditLog,
    Arc<dyn ContentAddressedStoragePort>,
) {
    let cas = Arc::new(ContentAddressedStorage::with_root(cas_root.to_path_buf()))
        as Arc<dyn ContentAddressedStoragePort>;
    let staging = FsBlobStaging::new(database.clone(), staging_config);
    let instance_id = InstanceId::new("hub-test").unwrap();
    let mut ingestor = CasHubIngestor::new(
        database.clone(),
        Arc::clone(&cas),
        staging.clone(),
        instance_id.clone(),
    );
    if let Some(idx) = indexer {
        ingestor = ingestor.with_indexer(idx);
    }
    let audit = BatchedAuditLog::start(database.clone());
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
    .with_uplink(UplinkPorts {
        staging: Arc::new(staging.clone()) as Arc<dyn BlobStaging>,
        ingestor: Arc::new(ingestor) as Arc<dyn Ingestor>,
    })
    .build();

    (hub, staging, audit, cas)
}

#[tokio::test]
async fn streaming_stage_validates_digest_max_size_quota_and_cleans_parts() {
    let (database, _pool) = db().await;
    let temp = tempfile::tempdir().unwrap();
    let staging_dir = temp.path().join("hub_staging");
    let config = BlobStagingConfig {
        staging_dir: staging_dir.clone(),
        max_blob_bytes: 32,
        staging_quota_bytes: 40,
        ttl: Duration::from_secs(3600),
    };
    let staging = FsBlobStaging::new(database.clone(), config);
    let (client_id, _token) = register_spoke(&database, "spoke-1", VaultSelector::all()).await;

    // Valid upload
    let payload = b"hello world blob payload".to_vec();
    let digest = sha256_digest(&payload);
    let staged = staging
        .stage(
            &digest,
            &client_id,
            Box::new(StdCursor::new(payload.clone())),
        )
        .await
        .unwrap();
    assert_eq!(staged.size_bytes, payload.len() as u64);
    assert!(!staged.already_staged);
    assert!(staging.staged_path(&client_id, &digest.to_hex()).is_file());
    assert_eq!(count_part_files(&staging_dir), 0);

    // Idempotent re-upload by same client
    let restaged = staging
        .stage(
            &digest,
            &client_id,
            Box::new(StdCursor::new(payload.clone())),
        )
        .await
        .unwrap();
    assert!(restaged.already_staged);

    // Digest mismatch leaves zero .part files
    let bad_err = staging
        .stage(
            &sha256_digest(b"different"),
            &client_id,
            Box::new(StdCursor::new(b"wrong bytes".to_vec())),
        )
        .await;
    assert!(matches!(bad_err, Err(HubError::DigestMismatch)));
    assert_eq!(count_part_files(&staging_dir), 0);

    // Oversized blob rejected and cleaned up
    let huge = vec![b'x'; 33];
    let huge_err = staging
        .stage(
            &sha256_digest(&huge),
            &client_id,
            Box::new(StdCursor::new(huge)),
        )
        .await;
    assert!(matches!(
        huge_err,
        Err(HubError::PayloadTooLarge { max_bytes: 32 })
    ));
    assert_eq!(count_part_files(&staging_dir), 0);

    // Quota exceeded (24 already committed + 20 > 40)
    let second = vec![b'y'; 20];
    let quota_err = staging
        .stage(
            &sha256_digest(&second),
            &client_id,
            Box::new(StdCursor::new(second)),
        )
        .await;
    assert!(matches!(quota_err, Err(HubError::QuotaExceeded)));
    assert_eq!(count_part_files(&staging_dir), 0);
}

#[tokio::test]
async fn head_blob_has_no_cross_vault_existence_oracle() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_secret", "Secret", "sensitive").await;
    insert_space(&pool, "sp_allowed", "Allowed", "personal").await;

    let bytes = b"vault isolated document bytes";
    let digest = sha256_digest(bytes);
    let hex = digest.to_hex();

    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES ('doc_secret', '/files/secret.txt', 'secret.txt', ?, '2026-12-01T00:00:00Z', ?, NULL)",
    )
    .bind(bytes.len() as i64)
    .bind(&hex)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES ('doc_secret', 'sp_secret')")
        .execute(&pool)
        .await
        .unwrap();

    let temp = tempfile::tempdir().unwrap();
    let staging = FsBlobStaging::new(
        database.clone(),
        BlobStagingConfig::for_data_dir(temp.path()),
    );

    let allowed_vault = VaultId::new("sp_allowed").unwrap();
    let (client_id, _token) = register_spoke(
        &database,
        "spoke-narrow",
        VaultSelector::only([allowed_vault.clone()]),
    )
    .await;
    let grant = Grant::spoke_write_only(VaultSelector::only([allowed_vault]));
    let principal = Principal::from_authenticated(client_id.clone(), grant);
    let scope = Policy::new()
        .permit::<Import>(&principal, &WriteTarget::AnyGranted)
        .unwrap()
        .scope()
        .clone();

    // Must report Missing for a blob living in a vault outside write_vaults.
    assert_eq!(
        staging
            .exists_for_scope(&digest, &client_id, &scope)
            .await
            .unwrap(),
        BlobPresence::Missing
    );

    // Once staged by this client, HEAD reports Present.
    staging
        .stage(
            &digest,
            &client_id,
            Box::new(StdCursor::new(bytes.to_vec())),
        )
        .await
        .unwrap();
    assert_eq!(
        staging
            .exists_for_scope(&digest, &client_id, &scope)
            .await
            .unwrap(),
        BlobPresence::Present {
            size_bytes: bytes.len() as u64
        }
    );
}

#[tokio::test]
async fn sweep_removes_expired_blobs_and_stale_parts_only() {
    let (database, pool) = db().await;
    let temp = tempfile::tempdir().unwrap();
    let staging_dir = temp.path().join("hub_staging");
    std::fs::create_dir_all(&staging_dir).unwrap();
    let (client_id, _token) = register_spoke(&database, "spoke-sweep", VaultSelector::all()).await;

    let old_digest = sha256_digest(b"old blob");
    let fresh_digest = sha256_digest(b"fresh blob");
    let client_dir = staging_dir.join(staging_store::client_staging_key(client_id.as_str()));
    std::fs::create_dir_all(&client_dir).unwrap();
    let old_path = client_dir.join(old_digest.to_hex());
    let fresh_path = client_dir.join(fresh_digest.to_hex());
    std::fs::write(&old_path, b"old blob").unwrap();
    std::fs::write(&fresh_path, b"fresh blob").unwrap();

    // Also add an unreferenced orphan file whose mtime is fresh (must NOT be swept before ttl).
    let fresh_orphan = client_dir.join(sha256_digest(b"fresh orphan").to_hex());
    std::fs::write(&fresh_orphan, b"fresh orphan").unwrap();

    let old_ts = (Utc::now() - ChronoDuration::hours(25)).to_rfc3339();
    let fresh_ts = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO hub_staged_blobs (client_id, sha256, size_bytes, uploaded_at) \
         VALUES (?, ?, 8, ?), (?, ?, 10, ?)",
    )
    .bind(client_id.as_str())
    .bind(old_digest.to_hex())
    .bind(old_ts)
    .bind(client_id.as_str())
    .bind(fresh_digest.to_hex())
    .bind(fresh_ts)
    .execute(&pool)
    .await
    .unwrap();

    let report =
        sweep_expired_staged_blobs(&database, &staging_dir, Duration::from_secs(24 * 3600))
            .await
            .unwrap();
    assert_eq!(report.removed_blobs, 1);
    assert!(!old_path.exists());
    assert!(fresh_path.exists());
    assert!(fresh_orphan.exists());

    // Zero-TTL sweep removes unreferenced orphan files too.
    let orphan_report = sweep_expired_staged_blobs(&database, &staging_dir, Duration::ZERO)
        .await
        .unwrap();
    assert!(!fresh_orphan.exists());
    assert!(orphan_report.removed_blobs >= 1);
}

#[tokio::test]
async fn end_to_end_spoke_uplink_over_loopback_deduplicates_and_adopts_into_cas() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_notes", "Notes", "personal").await;
    let (client_id, token) = register_spoke(
        &database,
        "mac-spoke",
        VaultSelector::only([VaultId::new("sp_notes").unwrap()]),
    )
    .await;

    let temp = tempfile::tempdir().unwrap();
    let cas_root = temp.path().join("cas");
    let staging_config = BlobStagingConfig::for_data_dir(temp.path());
    let indexer = Arc::new(RecordingIndexer {
        called: AtomicBool::new(false),
    });
    let (hub, staging, audit, cas) = build_hub(
        database.clone(),
        &cas_root,
        staging_config,
        Some(Arc::clone(&indexer) as Arc<dyn AdoptedDocumentIndexer>),
    );

    let grant_store: Arc<dyn GrantStore> =
        Arc::new(grant_store::SqlGrantStore::new(database.clone()));
    let auth: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(grant_store));
    let router = lattice_mcp::router(hub, auth, OriginHostPolicy::loopback());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let source_path = temp.path().join("architecture.md");
    let content = b"# Memory Hub\nEnd-to-end spoke uplink verification.\n";
    std::fs::write(&source_path, content).unwrap();
    let digest = SpokeHttpClient::hash_file(&source_path).await.unwrap();

    let hub_url = Url::parse(&format!("http://{addr}")).unwrap();
    let client = SpokeHttpClient::new(hub_url, Zeroizing::new(token)).unwrap();
    let meta = ImportMeta::new(ImportFilename::new("architecture.md").unwrap())
        .with_mime_type("text/markdown")
        .with_target_vault(VaultId::new("sp_notes").unwrap());

    // Push 1: HEAD 404 -> streaming PUT 201 -> import adopts into CAS.
    let first = client
        .uplink_file(&source_path, &digest, &meta)
        .await
        .unwrap();
    assert!(!first.deduplicated);
    assert!(!first.receipt.already_existed);
    assert!(first.receipt.indexing_queued);
    assert!(indexer.called.load(Ordering::SeqCst));
    assert!(cas.exists_by_hash(&digest.to_hex()).await.unwrap());
    assert!(!staging.staged_path(&client_id, &digest.to_hex()).exists());

    // Verify document + space membership + provenance rows persisted atomically.
    let doc_row = sqlx::query("SELECT checksum, owner_conversation_id FROM documents WHERE id = ?")
        .bind(&first.receipt.document.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(doc_row.get::<String, _>("checksum"), digest.to_hex());
    assert!(doc_row
        .get::<Option<String>, _>("owner_conversation_id")
        .is_none());

    let space_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_space_memberships WHERE document_id = ? AND space_id = 'sp_notes'",
    )
    .bind(&first.receipt.document.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(space_count, 1);

    let prov_row =
        sqlx::query("SELECT instance_id, trust FROM document_provenance WHERE document_id = ?")
            .bind(&first.receipt.document.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    // Anti-forgery: hub always stamps its own instance_id and never `owner`
    // for external client imports.
    assert_eq!(prov_row.get::<String, _>("instance_id"), "hub-test");
    assert_eq!(prov_row.get::<String, _>("trust"), "client");

    // CAS import journal intent is cleaned up once SQLite commits.
    let remaining_intents: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM file_intents WHERE store = 'library' AND kind = 'import' AND name = ?",
    )
    .bind(digest.to_hex())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining_intents, 0);

    // Push 2 (same content): HEAD 200 (deduplicated, skips PUT!) -> idempotent import.
    let second = client
        .uplink_file(&source_path, &digest, &meta)
        .await
        .unwrap();
    assert!(second.deduplicated);
    assert!(second.receipt.already_existed);
    assert_eq!(second.receipt.document.id, first.receipt.document.id);

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn durable_hub_uplink_job_runs_on_job_runtime() {
    // Hub DB + loopback server
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    let (_client_id, token) = register_spoke(
        &hub_db,
        "spoke-job",
        VaultSelector::only([VaultId::new("sp_work").unwrap()]),
    )
    .await;
    let temp = tempfile::tempdir().unwrap();
    let (hub, _staging, audit, cas) = build_hub(
        hub_db.clone(),
        &temp.path().join("hub-cas"),
        BlobStagingConfig::for_data_dir(temp.path()),
        None,
    );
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

    // Spoke DB + durable JobRuntime
    let (spoke_db, spoke_pool) = db().await;
    insert_space(&spoke_pool, "sp_work", "Work", "personal").await;
    spoke_store::save_spoke_settings(
        &spoke_db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(format!("http://{addr}")),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::Off,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();
    spoke_store::set_uplink_space_enabled(&spoke_db, "sp_work", true)
        .await
        .unwrap();

    let local_file = temp.path().join("notes.txt");
    let content = b"durable job uplink payload";
    std::fs::write(&local_file, content).unwrap();
    let digest = sha256_digest(content);
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, mime_type, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES ('local_doc_1', ?, 'notes.txt', 'text/plain', ?, '2026-12-01T00:00:00Z', ?, NULL)",
    )
    .bind(local_file.to_string_lossy().into_owned())
    .bind(content.len() as i64)
    .bind(digest.to_hex())
    .execute(&spoke_pool)
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(50));
    let handler = Arc::new(HubUplinkJobHandler::new(
        spoke_db.clone(),
        InstanceId::new("spoke-instance").unwrap(),
        Arc::new(StaticToken(Zeroizing::new(token))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();

    let service = HubUplinkService::new(spoke_db, Arc::clone(&jobs));
    let job_id = service
        .enqueue_document_if_configured("local_doc_1", &["sp_work".to_owned()])
        .await
        .unwrap()
        .expect("uplink job should be enqueued");

    let mut finished = false;
    for _ in 0..100 {
        let rec = jobs.store().get(&job_id).await.unwrap();
        if rec.status == JobStatus::Completed {
            finished = true;
            break;
        }
        assert_ne!(rec.status, JobStatus::Failed, "job failed: {rec:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(finished, "hub.uplink job did not complete in time");
    assert!(cas.exists_by_hash(&digest.to_hex()).await.unwrap());

    jobs.close();
    jobs.drain().await;
    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn scoped_spoke_cannot_import_unfiled_or_hijack_restricted_document() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_restricted", "Restricted", "restricted").await;
    insert_space(&pool, "sp_allowed", "Allowed", "personal").await;

    let bytes = b"restricted secret checksum collision payload";
    let digest = sha256_digest(bytes);
    let hex = digest.to_hex();

    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES ('doc_restr', '/files/restr.pdf', 'restr.pdf', ?, '2026-12-01T00:00:00Z', ?, NULL)",
    )
    .bind(bytes.len() as i64)
    .bind(&hex)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO document_space_memberships (document_id, space_id) \
         VALUES ('doc_restr', 'sp_restricted')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let temp = tempfile::tempdir().unwrap();
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let staging = FsBlobStaging::new(
        database.clone(),
        BlobStagingConfig::for_data_dir(temp.path()),
    );
    let ingestor = CasHubIngestor::new(
        database.clone(),
        cas,
        staging.clone(),
        InstanceId::new("hub-test").unwrap(),
    );

    let allowed = VaultId::new("sp_allowed").unwrap();
    let (client_id, _token) = register_spoke(
        &database,
        "spoke-scoped",
        VaultSelector::only([allowed.clone()]),
    )
    .await;
    let grant = Grant::spoke_write_only(VaultSelector::only([allowed.clone()]));
    let principal = Principal::from_authenticated(client_id.clone(), grant);
    let scope = Policy::new()
        .permit::<Import>(&principal, &WriteTarget::AnyGranted)
        .unwrap()
        .scope()
        .clone();

    staging
        .stage(
            &digest,
            &client_id,
            Box::new(StdCursor::new(bytes.to_vec())),
        )
        .await
        .unwrap();

    // #1: `target_vault: None` must fail closed for `Only(...)` spokes.
    let unfiled_req = ImportRequest {
        blob: digest,
        meta: ImportMeta::new(ImportFilename::new("attempt.pdf").unwrap()),
    };
    let unfiled_err = ingestor.import(&client_id, &scope, unfiled_req).await;
    assert!(matches!(
        unfiled_err,
        Err(HubError::Denied(Denied::NoWriteAccess))
    ));

    // #2: checksum collision with restricted doc must fail closed without mutating memberships.
    let collide_req = ImportRequest {
        blob: digest,
        meta: ImportMeta::new(ImportFilename::new("attempt.pdf").unwrap())
            .with_target_vault(allowed),
    };
    let collide_err = ingestor.import(&client_id, &scope, collide_req).await;
    assert!(matches!(
        collide_err,
        Err(HubError::Denied(Denied::NoWriteAccess))
    ));

    let leaked_links: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM document_space_memberships \
         WHERE document_id = 'doc_restr' AND space_id = 'sp_allowed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leaked_links, 0);
}

#[tokio::test]
async fn concurrent_clients_stage_and_consume_same_digest_independently() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_a", "A", "personal").await;
    insert_space(&pool, "sp_b", "B", "personal").await;

    let (client_a, _tok_a) = register_spoke(
        &database,
        "spoke-a",
        VaultSelector::only([VaultId::new("sp_a").unwrap()]),
    )
    .await;
    let (client_b, _tok_b) = register_spoke(
        &database,
        "spoke-b",
        VaultSelector::only([VaultId::new("sp_b").unwrap()]),
    )
    .await;

    let temp = tempfile::tempdir().unwrap();
    let cas = Arc::new(ContentAddressedStorage::with_root(temp.path().join("cas")))
        as Arc<dyn ContentAddressedStoragePort>;
    let staging = FsBlobStaging::new(
        database.clone(),
        BlobStagingConfig::for_data_dir(temp.path()),
    );
    let ingestor = CasHubIngestor::new(
        database.clone(),
        cas,
        staging.clone(),
        InstanceId::new("hub-test").unwrap(),
    );

    let payload = b"shared blob staged by two spokes".to_vec();
    let digest = sha256_digest(&payload);
    let hex = digest.to_hex();

    staging
        .stage(
            &digest,
            &client_a,
            Box::new(StdCursor::new(payload.clone())),
        )
        .await
        .unwrap();
    staging
        .stage(
            &digest,
            &client_b,
            Box::new(StdCursor::new(payload.clone())),
        )
        .await
        .unwrap();

    assert!(staging.staged_path(&client_a, &hex).is_file());
    assert!(staging.staged_path(&client_b, &hex).is_file());

    let grant_a = Grant::spoke_write_only(VaultSelector::only([VaultId::new("sp_a").unwrap()]));
    let scope_a = Policy::new()
        .permit::<Import>(
            &Principal::from_authenticated(client_a.clone(), grant_a),
            &WriteTarget::AnyGranted,
        )
        .unwrap()
        .scope()
        .clone();
    let grant_b = Grant::spoke_write_only(VaultSelector::only([VaultId::new("sp_b").unwrap()]));
    let scope_b = Policy::new()
        .permit::<Import>(
            &Principal::from_authenticated(client_b.clone(), grant_b),
            &WriteTarget::AnyGranted,
        )
        .unwrap()
        .scope()
        .clone();

    // Client A imports: its own staged file is removed while Client B's stays intact.
    let req_a = ImportRequest {
        blob: digest,
        meta: ImportMeta::new(ImportFilename::new("shared.txt").unwrap())
            .with_target_vault(VaultId::new("sp_a").unwrap()),
    };
    ingestor.import(&client_a, &scope_a, req_a).await.unwrap();

    assert!(!staging.staged_path(&client_a, &hex).exists());
    assert!(staging.staged_path(&client_b, &hex).is_file());
    assert_eq!(
        staging
            .exists_for_scope(&digest, &client_b, &scope_b)
            .await
            .unwrap(),
        BlobPresence::Present {
            size_bytes: payload.len() as u64
        }
    );
}

#[test]
fn spoke_http_client_rejects_non_loopback_plaintext_http() {
    let tok = || Zeroizing::new("secret-tok".to_owned());
    // Loopback HTTP and remote HTTPS are allowed by default.
    for ok_url in [
        "http://127.0.0.1:7420",
        "http://localhost:7420",
        "http://[::1]:7420",
        "https://hub.example.com",
    ] {
        assert!(
            SpokeHttpClient::new(Url::parse(ok_url).unwrap(), tok()).is_ok(),
            "expected {ok_url} to be allowed"
        );
    }
    // Non-loopback plaintext HTTP (including spoofed hostname) is rejected.
    for bad_url in [
        "http://hub.example.com:7420",
        "http://127.0.0.1.evil.com",
        "http://192.168.1.10:7420",
    ] {
        let url = Url::parse(bad_url).unwrap();
        assert!(
            SpokeHttpClient::new(url.clone(), tok()).is_err(),
            "expected {bad_url} to be rejected"
        );
        // Explicit insecure opt-in allows it.
        assert!(
            SpokeHttpClient::new_allowing_insecure_http(url, tok()).is_ok(),
            "expected explicit opt-in for {bad_url}"
        );
    }
}

#[test]
fn spoke_endpoint_preserves_reverse_proxy_subpath() {
    let cases = [
        ("https://example.com", "/mcp", "https://example.com/mcp"),
        (
            "https://example.com/",
            "/v1/blobs/abc",
            "https://example.com/v1/blobs/abc",
        ),
        (
            "https://example.com/lattice",
            "/mcp",
            "https://example.com/lattice/mcp",
        ),
        (
            "https://example.com/lattice/",
            "/v1/blobs/abc",
            "https://example.com/lattice/v1/blobs/abc",
        ),
        (
            "https://example.com/lattice/mcp",
            "/v1/blobs/abc",
            "https://example.com/lattice/v1/blobs/abc",
        ),
        (
            "https://example.com/my-mcp",
            "/mcp",
            "https://example.com/my-mcp/mcp",
        ),
    ];

    for (base, suffix, expected) in cases {
        let client =
            SpokeHttpClient::new(Url::parse(base).unwrap(), Zeroizing::new("tok".into())).unwrap();
        assert_eq!(client.endpoint(suffix).unwrap().as_str(), expected);
    }
}

#[test]
fn read_token_file_reads_valid_token_and_rejects_empty_or_oversized() {
    let temp = tempfile::tempdir().unwrap();

    let valid = temp.path().join("valid.tok");
    std::fs::write(&valid, "  cross-platform-secret\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&valid, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        read_token_file(&valid).unwrap().as_str(),
        "cross-platform-secret"
    );

    let empty = temp.path().join("empty.tok");
    std::fs::write(&empty, "   \n\t  ").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&empty, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(read_token_file(&empty).is_err());

    let oversized = temp.path().join("oversized.tok");
    std::fs::write(&oversized, vec![b'a'; (16 * 1024) + 1]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&oversized, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(read_token_file(&oversized).is_err());
}

#[cfg(unix)]
#[test]
fn read_token_file_accepts_owner_only_modes_and_rejects_shared_modes() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    for (mode, should_ok) in [(0o400, true), (0o600, true), (0o644, false), (0o640, false)] {
        let path = temp.path().join(format!("tok_{mode:o}"));
        std::fs::write(&path, "  secret-token-value\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let res = read_token_file(&path);
        assert_eq!(res.is_ok(), should_ok, "mode {mode:o} result: {res:?}");
        if should_ok {
            assert_eq!(res.unwrap().as_str(), "secret-token-value");
        }
    }
}
