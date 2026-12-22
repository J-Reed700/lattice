//! Integration tests for the Memory Hub Control Plane commands & repository
//! (clients, live grant updates, token rotation, policy previews, sensitivity
//! impact & triggers, safe owner-only bulk accept, keyset audit & JSONL export).

use super::pull_sync_tests::{build_pull_hub, register_client};
use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::commands::host_spoke::HostRestart;
use crate::features::hub::commands::{self, audit, clients, host_spoke, vaults};
use crate::features::hub::dto::{
    HubAuditQueryDto, HubCreateClientRequestDto, HubGrantDto, HubSaveHostConfigRequestDto,
    HubSaveSpokeConfigRequestDto,
};
use crate::features::hub::repository::{
    control_store, grant_store, proposal_store, pull_sync_store,
};
use crate::features::hub::runtime_host::{HubHostController, HubHostRuntimeState};
use crate::features::hub::uplink::{EnvOrFileTokenProvider, SpokeTokenProvider};
use crate::features::hub::HubHandle;
use async_trait::async_trait;
use axum::routing::get;
use futures::StreamExt;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    ClientId, FactKind, FactScope, Grant, GrantableSensitivity, InstanceId, OperationId, Proposal,
    ProposalId, ProposalPayload, Provenance, Trust, Validity, VaultId, VaultSelector,
};
use lattice_hub::ports::GrantStore;
use lattice_mcp::{BearerTokens, OriginHostPolicy};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

/// Lattice as it is when started with no `LATTICE_HUB_TOKEN`, whatever the
/// environment of the test run holds.
struct SavedTokens;

#[async_trait]
impl SpokeTokenProvider for SavedTokens {
    async fn resolve(
        &self,
        credential_ref: Option<&str>,
    ) -> lattice_core::shared::error::Result<Zeroizing<String>> {
        EnvOrFileTokenProvider.resolve(credential_ref).await
    }
}

/// Lattice started with `LATTICE_HUB_TOKEN`.
struct EnvironmentToken;

#[async_trait]
impl SpokeTokenProvider for EnvironmentToken {
    async fn resolve(
        &self,
        _credential_ref: Option<&str>,
    ) -> lattice_core::shared::error::Result<Zeroizing<String>> {
        Ok(Zeroizing::new("environment-token".into()))
    }

    fn overrides_saved(&self) -> bool {
        true
    }
}

/// The Hub token files in `dir`.
fn token_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".token"))
        .collect()
}

async fn setup() -> (Database, SqlitePool) {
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

#[tokio::test]
async fn client_lifecycle_live_grant_update_token_rotation_and_restricted_rejection() {
    let (db, _pool) = setup().await;

    // Restricted ceiling must be rejected at the domain boundary.
    let bad = clients::hub_create_client_impl(
        &db,
        HubCreateClientRequestDto {
            name: "Bad".into(),
            preset: None,
            grant: Some(HubGrantDto {
                read_vaults_mode: "all".into(),
                read_vault_ids: vec![],
                read_ceiling: Some("restricted".into()),
                include_personal_memory: true,
                write_vaults_mode: "only".into(),
                write_vault_ids: vec![],
                capabilities: vec!["search".into()],
                auto_accept_pool_memory: false,
            }),
        },
    )
    .await;
    assert!(bad.is_err());

    // Create builder client and verify initial token works via SqlGrantStore.
    let created = clients::hub_create_client_impl(
        &db,
        HubCreateClientRequestDto {
            name: "Builder Desktop".into(),
            preset: Some("builder".into()),
            grant: None,
        },
    )
    .await
    .unwrap();
    let store = grant_store::SqlGrantStore::new(db.clone());
    let old_digest = grant_store::hash_bearer_token(&created.token);
    let (_, initial_grant) = store.by_token(&old_digest).await.unwrap().unwrap();
    assert_eq!(initial_grant.read_ceiling().unwrap().as_str(), "personal");

    // Live grant update takes effect immediately on next lookup.
    clients::hub_update_client_grant_impl(
        &db,
        created.client_id.clone(),
        HubGrantDto {
            read_vaults_mode: "all".into(),
            read_vault_ids: vec![],
            read_ceiling: Some("sensitive".into()),
            include_personal_memory: true,
            write_vaults_mode: "all".into(),
            write_vault_ids: vec![],
            capabilities: vec!["search".into(), "read".into(), "recall".into()],
            auto_accept_pool_memory: false,
        },
    )
    .await
    .unwrap();
    let (_, updated_grant) = store.by_token(&old_digest).await.unwrap().unwrap();
    assert_eq!(updated_grant.read_ceiling().unwrap().as_str(), "sensitive");

    // Token rotation invalidates old token immediately and activates new token.
    let rotated = clients::hub_rotate_client_token_impl(&db, created.client_id.clone())
        .await
        .unwrap();
    assert_ne!(rotated.token, created.token);
    assert!(store.by_token(&old_digest).await.unwrap().is_none());
    let new_digest = grant_store::hash_bearer_token(&rotated.token);
    assert!(store.by_token(&new_digest).await.unwrap().is_some());

    // Revocation invalidates rotated token immediately.
    assert!(
        clients::hub_revoke_client_impl(&db, created.client_id.clone())
            .await
            .unwrap()
    );
    assert!(store.by_token(&new_digest).await.unwrap().is_none());
}

#[tokio::test]
async fn vault_sensitivity_change_bumps_scope_generation_and_reports_impact() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_health", "Health", "restricted").await;

    clients::hub_create_client_impl(
        &db,
        HubCreateClientRequestDto {
            name: "Claude Code".into(),
            preset: Some("owner".into()),
            grant: None,
        },
    )
    .await
    .unwrap();

    let preview =
        vaults::hub_preview_sensitivity_change_impl(&db, "sp_health".into(), "personal".into())
            .await
            .unwrap();
    assert_eq!(preview.gaining_read.len(), 1);
    assert_eq!(preview.gaining_read[0].name, "Claude Code");
    let confirmed = vec![preview.gaining_read[0].id.clone()];

    let gen_before: i64 = sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let set = |confirmed: Vec<String>| {
        vaults::hub_set_space_sensitivity_impl(
            &db,
            "sp_health".into(),
            "personal".into(),
            confirmed,
        )
    };
    // A client the user was not shown stops the change.
    assert!(matches!(set(vec![]).await, Err(AppError::InvalidInput(_))));
    let unchanged: String =
        sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = 'sp_health'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unchanged, "restricted");
    set(confirmed).await.unwrap();
    let gen_after_space: i64 =
        sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(gen_after_space > gen_before);

    // Updating default_vault_sensitivity must also bump hub_scope_state.generation!
    vaults::hub_set_default_vault_sensitivity_impl(&db, "sensitive".into())
        .await
        .unwrap();
    let gen_after_default: i64 =
        sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(gen_after_default > gen_after_space);
}

#[tokio::test]
async fn accept_owner_proposals_never_accepts_untrusted_or_external_client_proposals() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    let client = grant_store::create_client(&db, "Spoke Mac", &Grant::owner_default())
        .await
        .unwrap();
    let cid = ClientId::new(client.id.as_str()).unwrap();
    let inst = InstanceId::new("inst_spoke_1").unwrap();

    let make_proposal = |op: &str, trust: Trust, statement: &str| Proposal {
        id: ProposalId::new(format!("prop_{op}")).unwrap(),
        client_id: cid.clone(),
        operation_id: OperationId::new(op).unwrap(),
        payload: ProposalPayload::Remember {
            statement: statement.into(),
            kind: FactKind::UserFact,
            scope: FactScope::Space(VaultId::new("sp_work").unwrap()),
            validity: Validity::default(),
            evidence: vec![],
        },
        provenance: Provenance {
            instance: inst.clone(),
            client: Some(cid.clone()),
            trust,
            observed_at: chrono::Utc::now(),
        },
        evidence_trust: trust,
        state: lattice_hub::domain::ProposalState::Pending,
        created_at: chrono::Utc::now(),
        decided_at: None,
    };

    proposal_store::enqueue_proposal(&db, &make_proposal("op_owner", Trust::Owner, "Owner fact"))
        .await
        .unwrap();
    proposal_store::enqueue_proposal(
        &db,
        &make_proposal("op_client", Trust::Client, "Agent fact"),
    )
    .await
    .unwrap();
    proposal_store::enqueue_proposal(
        &db,
        &make_proposal("op_untrusted", Trust::Untrusted, "Injected web fact"),
    )
    .await
    .unwrap();

    assert_eq!(
        commands::hub_pending_proposal_count_impl(&db)
            .await
            .unwrap(),
        3
    );
    let bulk = commands::hub_accept_owner_proposals_impl(&db)
        .await
        .unwrap();
    assert_eq!(bulk.accepted_count, 1);
    assert_eq!(
        commands::hub_pending_proposal_count_impl(&db)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn audit_keyset_pagination_jsonl_export_and_spoke_token_file_security() {
    let (db, pool) = setup().await;

    for i in 0..5 {
        let outcome = if i % 2 == 0 {
            "ok"
        } else {
            "denied:forbidden_vault:sp_secret"
        };
        sqlx::query(
            "INSERT INTO hub_audit (at, client_id, operation, outcome, result_ids_json, latency_ms) \
             VALUES (?, 'c1', 'search', ?, '[\"p1\",\"p2\"]', ?)",
        )
        .bind(format!("2026-12-20T12:00:0{i}Z"))
        .bind(outcome)
        .bind(10 + i)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Keyset paginate all 5 entries with page_size = 2 -> zero duplicates, zero gaps.
    let mut seen = HashSet::new();
    let mut cursor = None;
    loop {
        let page = audit::hub_list_audit_entries_impl(
            &db,
            Some(HubAuditQueryDto {
                page_size: Some(2),
                cursor: cursor.clone(),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
        for entry in &page.entries {
            assert!(seen.insert(entry.id));
            assert_eq!(entry.result_count, 2);
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 5);

    // Denied filter returns exactly the 2 denied entries.
    let denied = audit::hub_list_audit_entries_impl(
        &db,
        Some(HubAuditQueryDto {
            outcome_class: Some("denied".into()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(denied.entries.len(), 2);

    // An export that fails leaves the file it would have replaced alone.
    let tmp = tempfile::tempdir().unwrap();
    let export_path = tmp.path().join("audit.jsonl");
    std::fs::write(&export_path, "last month").unwrap();
    let bad = HubAuditQueryDto {
        outcome_class: Some("nonsense".into()),
        ..Default::default()
    };
    assert!(
        audit::hub_export_audit_jsonl_impl(&db, Some(bad), &export_path)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&export_path).unwrap(), "last month");

    // Streamed JSONL export writes all 5 lines.
    let count = audit::hub_export_audit_jsonl_impl(&db, None, &export_path)
        .await
        .unwrap();
    assert_eq!(count, 5);
    let content = std::fs::read_to_string(&export_path).unwrap();
    assert_eq!(content.lines().count(), 5);

    // Saving spoke config writes token to 0600 file, never plaintext in SQLite.
    let spoke_status = host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        None,
        HubSaveSpokeConfigRequestDto {
            role: "spoke".into(),
            hub_url: Some("https://hub.example.com".into()),
            token: Some("super-secret-bearer-token-256".into()),
            memory_forwarding: "propose_to_hub".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(spoke_status.role, "spoke");
    assert!(spoke_status.has_credential);
    let cred_ref: String =
        sqlx::query_scalar("SELECT credential_ref FROM hub_spoke_settings WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!cred_ref.contains("super-secret-bearer-token-256"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cred_ref).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

fn spoke_config(hub_url: Option<&str>, token: Option<&str>) -> HubSaveSpokeConfigRequestDto {
    HubSaveSpokeConfigRequestDto {
        role: "spoke".into(),
        hub_url: hub_url.map(str::to_owned),
        token: token.map(str::to_owned),
        memory_forwarding: "off".into(),
    }
}

#[tokio::test]
async fn a_saved_token_is_never_sent_to_another_hub() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let save = |url: Option<&'static str>, token: Option<&'static str>| {
        host_spoke::hub_save_spoke_config_impl(
            &db,
            tmp.path(),
            &SavedTokens,
            None,
            spoke_config(url, token),
        )
    };
    let first = "https://hub.example.com";
    save(Some(first), Some("first-token")).await.unwrap();

    // Another address needs its own token, for a save and for a test.
    for other in [
        "https://other.example.com",
        "https://hub.example.com:8443",
        "http://hub.example.com",
    ] {
        assert!(matches!(
            save(Some(other), None).await,
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            host_spoke::hub_test_hub_connection_impl(
                &db,
                &SavedTokens,
                Some(other.to_owned()),
                None
            )
            .await,
            Err(AppError::InvalidInput(_))
        ));
    }
    let status = host_spoke::hub_get_spoke_status_impl(&db, &SavedTokens)
        .await
        .unwrap();
    assert_eq!(status.hub_url.as_deref(), Some(first), "nothing was saved");

    // The same Hub keeps its token, also under another path.
    let status = save(Some("https://hub.example.com/lattice/"), None)
        .await
        .unwrap();
    assert!(status.has_credential);
    assert_eq!(
        status.hub_url.as_deref(),
        Some("https://hub.example.com/lattice")
    );

    // Clearing the address deletes the saved token immediately so it can never
    // be inherited by a different Hub (even after switching via LATTICE_HUB_TOKEN).
    let cleared = save(None, None).await.unwrap();
    assert!(!cleared.has_credential);
    assert!(
        token_files(tmp.path()).is_empty(),
        "the first token is gone"
    );
    let no_token_other = save(Some("https://other.example.com"), None).await.unwrap();
    assert!(!no_token_other.has_credential);
    save(Some("https://other.example.com"), Some("second-token"))
        .await
        .unwrap();
    assert_eq!(token_files(tmp.path()).len(), 1);
}

#[tokio::test]
async fn a_token_from_the_environment_is_never_sent_to_another_hub() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let save = |url: Option<&'static str>, token: Option<&'static str>| {
        host_spoke::hub_save_spoke_config_impl(
            &db,
            tmp.path(),
            &EnvironmentToken,
            None,
            spoke_config(url, token),
        )
    };
    // Save Hub A with a file-backed token first (without env override).
    host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        None,
        spoke_config(Some("https://hub.example.com"), Some("hub-a-token")),
    )
    .await
    .unwrap();
    assert_eq!(token_files(tmp.path()).len(), 1);

    let other = "https://other.example.com";
    assert!(save(Some(other), None).await.is_err());
    assert!(host_spoke::hub_test_hub_connection_impl(
        &db,
        &EnvironmentToken,
        Some(other.into()),
        None
    )
    .await
    .is_err());
    // A typed token would be saved and then never used.
    assert!(save(Some(other), Some("typed")).await.is_err());
    assert_eq!(token_files(tmp.path()).len(), 1);

    // Clearing the address first deletes Hub A's token file so saving Hub B
    // under LATTICE_HUB_TOKEN never pairs Hub B with Hub A's credential_ref.
    save(None, None).await.unwrap();
    assert!(token_files(tmp.path()).is_empty());
    save(Some(other), None).await.unwrap();
    let after_env_unset = host_spoke::hub_get_spoke_status_impl(&db, &SavedTokens)
        .await
        .unwrap();
    assert!(!after_env_unset.has_credential);
    assert!(token_files(tmp.path()).is_empty());
}

#[tokio::test]
async fn a_connection_that_cannot_be_saved_keeps_the_token_that_works() {
    let (db, pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let save = |token: &'static str| {
        host_spoke::hub_save_spoke_config_impl(
            &db,
            tmp.path(),
            &SavedTokens,
            None,
            spoke_config(Some("https://hub.example.com"), Some(token)),
        )
    };
    save("working-token").await.unwrap();
    let working = token_files(tmp.path());
    sqlx::query(
        "CREATE TRIGGER refuse_save BEFORE UPDATE ON hub_spoke_settings \
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert!(save("new-token").await.is_err());
    assert_eq!(token_files(tmp.path()), working);
    let saved = std::fs::read_to_string(tmp.path().join(&working[0])).unwrap();
    assert_eq!(saved.trim(), "working-token");
}

#[tokio::test]
async fn a_sync_shows_as_running_only_while_something_is_running_it() {
    use lattice_core::shared::runtime::jobs::JobRuntime;

    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = || async {
        host_spoke::hub_get_spoke_status_impl(&db, &SavedTokens)
            .await
            .unwrap()
            .pull_sync
    };
    // No handler is registered, so a submitted job stays queued.
    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_secs(60));
    assert!(
        host_spoke::hub_start_pull_sync_impl(&db, Arc::clone(&jobs), false)
            .await
            .is_err(),
        "not connected to a Hub yet"
    );
    host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        Some(jobs.as_ref()),
        spoke_config(Some("https://hub.example.com"), Some("token")),
    )
    .await
    .unwrap();

    // Left behind by a sync whose job no longer exists.
    pull_sync_store::begin_or_resume_sync(&db, "https://hub.example.com", false)
        .await
        .unwrap();
    let abandoned = state().await;
    assert_eq!(abandoned.state, "failed");
    assert!(abandoned.last_error.is_some());

    let sync_job_id = host_spoke::hub_start_pull_sync_impl(&db, Arc::clone(&jobs), false)
        .await
        .unwrap();
    assert_eq!(state().await.state, "running");

    // Switching to another Hub cancels pending spoke jobs so nothing queued for
    // Hub A is ever sent to Hub B.
    let uplink_job_id =
        crate::features::hub::uplink::HubUplinkService::new(db.clone(), Arc::clone(&jobs))
            .enqueue_document("doc_1", None)
            .await
            .unwrap();
    let forward_job_id = crate::features::hub::memory_forwarding::HubMemoryForwardingService::new(
        db.clone(),
        Arc::clone(&jobs),
    )
    .enqueue("mem_1")
    .await
    .unwrap();
    host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        Some(jobs.as_ref()),
        spoke_config(Some("https://other.example.com"), Some("other-token")),
    )
    .await
    .unwrap();
    for id in [&sync_job_id, &uplink_job_id, &forward_job_id] {
        let rec = jobs.store().get(id).await.unwrap();
        assert_eq!(
            rec.status,
            lattice_core::shared::runtime::jobs::JobStatus::Cancelled,
            "job {id} should be cancelled when switching Hub URLs"
        );
    }
}

fn test_handle(db: &Database, data_dir: &Path, router: axum::Router) -> HubHandle {
    let (hub, audit) = build_pull_hub(db.clone(), InstanceId::new("hub-host").unwrap());
    let staging = FsBlobStaging::new(db.clone(), BlobStagingConfig::for_data_dir(data_dir));
    HubHandle::for_tests(router, hub, staging, audit)
}

fn bound_addr(state: HubHostRuntimeState) -> SocketAddr {
    match state {
        HubHostRuntimeState::Running { bound_addr, .. } => bound_addr.parse().unwrap(),
        other => panic!("the server is not running: {other:?}"),
    }
}

#[tokio::test]
async fn stopping_the_server_does_not_wait_for_a_request_that_never_ends() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let in_handler = Arc::clone(&entered);
    let router = axum::Router::new().route(
        "/slow",
        get(move || async move {
            in_handler.notify_one();
            std::future::pending::<()>().await;
        }),
    );
    let controller = HubHostController::new();
    let any_port: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let addr = bound_addr(
        controller
            .start(any_port, test_handle(&db, tmp.path(), router))
            .await
            .unwrap(),
    );
    let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
    client
        .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    entered.notified().await;

    let stopped = tokio::time::timeout(
        Duration::from_secs(30),
        controller.stop(Duration::from_millis(20)),
    )
    .await
    .expect("stop must not wait for the client");
    assert_eq!(stopped, HubHostRuntimeState::Stopped);
    let mut answer = String::new();
    client.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn stopping_the_server_cuts_off_a_download_and_never_ends_it_as_if_complete() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let router = axum::Router::new()
        .route(
            "/endless",
            get(|| async {
                let part = || async { Ok::<_, std::io::Error>("part of a file") };
                axum::body::Body::from_stream(
                    futures::stream::once(part()).chain(futures::stream::pending()),
                )
            }),
        )
        .route("/whole", get(|| async { "whole" }));
    let controller = HubHostController::new();
    let addr = bound_addr(
        controller
            .start(
                "127.0.0.1:0".parse().unwrap(),
                test_handle(&db, tmp.path(), router),
            )
            .await
            .unwrap(),
    );
    let whole = reqwest::get(format!("http://{addr}/whole")).await.unwrap();
    assert_eq!(whole.content_length(), Some(5));
    let mut download = reqwest::get(format!("http://{addr}/endless"))
        .await
        .unwrap();
    let first = download.chunk().await.unwrap().unwrap();
    assert_eq!(first, "part of a file");

    controller.stop(Duration::from_millis(20)).await;

    let rest = tokio::time::timeout(Duration::from_secs(30), download.chunk())
        .await
        .expect("the download must end");
    assert!(rest.is_err(), "a cut-off download must not look complete");
}

#[tokio::test]
async fn an_address_in_use_leaves_the_running_server_alone_and_switching_off_stops_it() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let handle = || test_handle(&db, tmp.path(), axum::Router::new());
    let controller = HubHostController::new();
    let first = bound_addr(
        controller
            .start("127.0.0.1:0".parse().unwrap(), handle())
            .await
            .unwrap(),
    );

    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    assert!(controller
        .start(taken.local_addr().unwrap(), handle())
        .await
        .is_err());
    assert_eq!(bound_addr(controller.status().await), first);
    tokio::net::TcpStream::connect(first).await.unwrap();

    // The same address again is a restart.
    let restarted = controller.start(first, handle()).await.unwrap();
    assert_eq!(bound_addr(restarted), first);

    let saved = host_spoke::hub_save_host_config_impl(
        &db,
        &controller,
        HubSaveHostConfigRequestDto {
            enabled: false,
            auto_start: false,
            bind_addr: first.to_string(),
            allow_hosts: vec![],
            allow_origins: vec![],
        },
    )
    .await
    .unwrap();
    assert_eq!(saved.status.state, "stopped");
    assert_eq!(controller.status().await, HubHostRuntimeState::Stopped);
}

#[tokio::test]
async fn a_server_that_cannot_restart_after_a_change_of_access_is_stopped() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let controller = HubHostController::new();
    let addr = bound_addr(
        controller
            .start(
                "127.0.0.1:0".parse().unwrap(),
                test_handle(&db, tmp.path(), axum::Router::new()),
            )
            .await
            .unwrap(),
    );
    let save = |bind_addr: String, allow_hosts: &[&str]| {
        host_spoke::hub_save_host_config_impl(
            &db,
            &controller,
            HubSaveHostConfigRequestDto {
                enabled: true,
                auto_start: false,
                bind_addr,
                allow_hosts: allow_hosts.iter().map(|host| (*host).to_owned()).collect(),
                allow_origins: vec![],
            },
        )
    };

    let unchanged = save(addr.to_string(), &[]).await.unwrap();
    assert_eq!(unchanged.restart, HostRestart::NotNeeded);
    let any_port = save("127.0.0.1:0".into(), &[]).await.unwrap();
    assert_eq!(any_port.restart, HostRestart::NotNeeded);
    let moved = save("127.0.0.1:1".into(), &[]).await.unwrap();
    assert_eq!(moved.restart, HostRestart::ToMove);
    let opened = save("127.0.0.1:1".into(), &["hub.example.com"])
        .await
        .unwrap();
    assert_eq!(opened.restart, HostRestart::ToApplyAccess);

    controller.stop_after_failure("no restart".into()).await;
    assert_eq!(
        controller.status().await,
        HubHostRuntimeState::Failed {
            message: "no restart".into()
        }
    );
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn a_token_is_not_sent_over_plain_http_to_another_machine() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let refused = host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        None,
        spoke_config(Some("http://192.0.2.10:7420"), Some("token")),
    )
    .await;
    assert!(matches!(refused, Err(AppError::InvalidInput(_))));
    host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        &SavedTokens,
        None,
        spoke_config(Some("http://127.0.0.1:7420"), Some("token")),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_connection_test_tells_a_refused_token_from_a_hub_that_is_not_there() {
    let (hub_db, _pool) = setup().await;
    let grant = Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL);
    let (_, token) = register_client(&hub_db, "Laptop", &grant).await;
    let (hub, audit) = build_pull_hub(hub_db.clone(), InstanceId::new("hub-probe").unwrap());
    let auth = Arc::new(BearerTokens::new(Arc::new(
        grant_store::SqlGrantStore::new(hub_db),
    )));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = lattice_mcp::router(hub, auth, OriginHostPolicy::loopback());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let (spoke_db, _pool) = setup().await;
    let test = |url: String, token: String| {
        let db = &spoke_db;
        async move {
            host_spoke::hub_test_hub_connection_impl(db, &SavedTokens, Some(url), Some(token))
                .await
                .unwrap()
        }
    };
    let accepted = test(url.clone(), token.clone()).await;
    assert!(accepted.reachable && accepted.authenticated);
    assert!(accepted.tools.iter().any(|tool| tool == "search"));

    let refused = test(url.clone(), "lh_not_a_real_token".into()).await;
    assert!(refused.reachable && !refused.authenticated);

    // Nothing listens on this port once the listener that reserved it is gone.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let absent = test(nobody.clone(), token).await;
    assert!(!absent.reachable && !absent.authenticated);
    assert!(!absent.message.contains(&nobody), "{}", absent.message);

    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn host_settings_refuse_entries_the_server_could_not_start_with() {
    let (db, _pool) = setup().await;
    let controller = HubHostController::new();
    let request = |bind: &str, origin: &str| HubSaveHostConfigRequestDto {
        enabled: false,
        auto_start: true,
        bind_addr: bind.into(),
        allow_hosts: vec![" hub.example.com ".into(), String::new()],
        allow_origins: vec![origin.into()],
    };
    for bad in [
        request("localhost", "https://claude.ai"),
        request("127.0.0.1:7420", "not an origin"),
    ] {
        assert!(matches!(
            host_spoke::hub_save_host_config_impl(&db, &controller, bad).await,
            Err(AppError::InvalidInput(_))
        ));
    }
    // Set in another part of the settings, while this form was open.
    vaults::hub_set_default_vault_sensitivity_impl(&db, "sensitive".into())
        .await
        .unwrap();
    let saved = host_spoke::hub_save_host_config_impl(
        &db,
        &controller,
        request("127.0.0.1:7421", "https://claude.ai"),
    )
    .await
    .unwrap();
    assert_eq!(
        saved.restart,
        HostRestart::NotNeeded,
        "a stopped server has nothing to restart"
    );
    assert_eq!(saved.status.configured_bind_addr, "127.0.0.1:7421");
    assert_eq!(saved.status.allow_hosts, vec!["hub.example.com".to_owned()]);
    assert_eq!(saved.status.default_vault_sensitivity, "sensitive");
}

#[tokio::test]
async fn access_preview_and_vault_counts_match_what_recall_can_serve() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('chat', 'Chat', 'sp_work', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO conversation_memory_state (conversation_id) VALUES ('chat')")
        .execute(&pool)
        .await
        .unwrap();
    // Only what a chat learns about the user is shared with its space.
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, \
             created_at, updated_at) \
         VALUES ('fact', 'chat', 'user_fact', 'Fact', 1, 1, \
                 '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'), \
                ('decision', 'chat', 'decision', 'Decision', 1, 1, \
                 '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let vaults = control_store::list_vaults(&db).await.unwrap();
    let work = vaults.iter().find(|v| v.space_id == "sp_work").unwrap();
    assert_eq!(work.memory_count, 1);
    let ready = control_store::load_memory_exposure(&db, "fact")
        .await
        .unwrap();
    assert!(ready.recallable && ready.syncable);

    // Out of date is out of recall, but a copy is still kept in sync.
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, valid_until) \
         VALUES ('fact', '2020-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let expired = control_store::load_memory_exposure(&db, "fact")
        .await
        .unwrap();
    assert!(!expired.recallable && expired.syncable);
    sqlx::query("UPDATE conversation_memory_attributes SET valid_until = NULL")
        .execute(&pool)
        .await
        .unwrap();

    // An edited chat's memories are not served until they are rebuilt.
    sqlx::query(
        "UPDATE conversation_memory_state SET validity = 'rebuild_required' \
         WHERE conversation_id = 'chat'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let rebuilding = control_store::load_memory_exposure(&db, "fact")
        .await
        .unwrap();
    assert!(!rebuilding.recallable && !rebuilding.syncable);

    // An archived space is out of sight in the app, not out of reach of clients.
    sqlx::query("UPDATE conversation_spaces SET is_archived = 1 WHERE id = 'sp_work'")
        .execute(&pool)
        .await
        .unwrap();
    let vaults = control_store::list_vaults(&db).await.unwrap();
    let work = vaults.iter().find(|v| v.space_id == "sp_work").unwrap();
    assert!(work.is_archived);
    assert_eq!(work.memory_count, 0, "a chat being rebuilt serves nothing");
}

#[tokio::test]
async fn a_sensitivity_change_counts_personal_memories_and_shared_documents() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_a", "A", "sensitive").await;
    insert_space(&pool, "sp_b", "B", "personal").await;
    let client = |vault: &'static str, personal: bool| HubCreateClientRequestDto {
        name: vault.into(),
        preset: None,
        grant: Some(HubGrantDto {
            read_vaults_mode: "only".into(),
            read_vault_ids: vec![vault.into()],
            read_ceiling: Some("personal".into()),
            include_personal_memory: personal,
            write_vaults_mode: "only".into(),
            write_vault_ids: vec![],
            capabilities: vec!["search".into(), "recall".into()],
            auto_accept_pool_memory: false,
        }),
    };
    let only_b = clients::hub_create_client_impl(&db, client("sp_b", false))
        .await
        .unwrap();
    let reads_personal = clients::hub_create_client_impl(&db, client("sp_b", true))
        .await
        .unwrap();
    let gaining = || async {
        let mut ids: Vec<String> =
            vaults::hub_preview_sensitivity_change_impl(&db, "sp_a".into(), "personal".into())
                .await
                .unwrap()
                .gaining_read
                .into_iter()
                .map(|client| client.id)
                .collect();
        ids.sort();
        ids
    };
    assert!(gaining().await.is_empty(), "neither client is granted A");

    // A personal memory follows the sensitivity of the space it was learned in.
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('chat', 'Chat', 'sp_a', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO conversation_memory_state (conversation_id) VALUES ('chat')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, \
             created_at, updated_at) \
         VALUES ('fact', 'chat', 'user_fact', 'Fact', 1, 1, \
                 '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind) \
         VALUES ('fact', 'personal')",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        gaining().await,
        std::slice::from_ref(&reads_personal.client_id)
    );

    // A document filed in both spaces is as sensitive as the stricter one.
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) \
         VALUES ('doc', '/vault/doc.md', 'doc.md', 100, '2026-12-01T00:00:00Z', 'sum')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for space in ["sp_a", "sp_b"] {
        sqlx::query(
            "INSERT INTO document_space_memberships (document_id, space_id) VALUES ('doc', ?)",
        )
        .bind(space)
        .execute(&pool)
        .await
        .unwrap();
    }
    let mut both = vec![only_b.client_id, reads_personal.client_id];
    both.sort();
    assert_eq!(
        gaining().await,
        both,
        "each could now read the shared document"
    );
}
