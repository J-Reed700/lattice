//! Integration tests for the Memory Hub Control Plane commands & repository
//! (clients, live grant updates, token rotation, policy previews, sensitivity
//! impact & triggers, safe owner-only bulk accept, keyset audit & JSONL export).

use super::pull_sync_tests::{build_pull_hub, register_client};
use crate::features::hub::commands::{self, audit, clients, host_spoke, vaults};
use crate::features::hub::dto::{
    HubAuditQueryDto, HubCreateClientRequestDto, HubGrantDto, HubSaveHostConfigRequestDto,
    HubSaveSpokeConfigRequestDto,
};
use crate::features::hub::repository::{control_store, grant_store, proposal_store};
use crate::features::hub::runtime_host::HubHostController;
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
use std::sync::Arc;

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

    let gen_before: i64 = sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    vaults::hub_set_space_sensitivity_impl(&db, "sp_health".into(), "personal".into())
        .await
        .unwrap();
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

    // Streamed JSONL export writes all 5 lines.
    let tmp = tempfile::tempdir().unwrap();
    let export_path = tmp.path().join("audit.jsonl");
    let count = audit::hub_export_audit_jsonl_impl(&db, None, export_path.display().to_string())
        .await
        .unwrap();
    assert_eq!(count, 5);
    let content = std::fs::read_to_string(&export_path).unwrap();
    assert_eq!(content.lines().count(), 5);

    // Saving spoke config writes token to 0600 file, never plaintext in SQLite.
    let spoke_status = host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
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
        host_spoke::hub_save_spoke_config_impl(&db, tmp.path(), spoke_config(url, token))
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
            host_spoke::hub_test_hub_connection_impl(&db, Some(other.to_owned()), None).await,
            Err(AppError::InvalidInput(_))
        ));
    }
    let status = host_spoke::hub_get_spoke_status_impl(&db).await.unwrap();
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

    // Clearing the address does not free the token for the next one.
    save(None, None).await.unwrap();
    assert!(save(Some("https://other.example.com"), None).await.is_err());
    save(Some("https://other.example.com"), Some("second-token"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_token_is_not_sent_over_plain_http_to_another_machine() {
    let (db, _pool) = setup().await;
    let tmp = tempfile::tempdir().unwrap();
    let refused = host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
        spoke_config(Some("http://192.0.2.10:7420"), Some("token")),
    )
    .await;
    assert!(matches!(refused, Err(AppError::InvalidInput(_))));
    host_spoke::hub_save_spoke_config_impl(
        &db,
        tmp.path(),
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
            host_spoke::hub_test_hub_connection_impl(db, Some(url), Some(token))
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
        default_vault_sensitivity: "sensitive".into(),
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
    let saved = host_spoke::hub_save_host_config_impl(
        &db,
        &controller,
        request("127.0.0.1:7421", "https://claude.ai"),
    )
    .await
    .unwrap();
    assert!(
        !saved.needs_restart,
        "a stopped server has nothing to restart"
    );
    assert_eq!(saved.status.configured_bind_addr, "127.0.0.1:7421");
    assert_eq!(saved.status.allow_hosts, vec!["hub.example.com".to_owned()]);
    assert_eq!(saved.status.default_vault_sensitivity, "sensitive");
}

#[tokio::test]
async fn access_preview_and_vault_counts_match_what_recall_can_serve() {
    use lattice_hub::domain::MemoryVisibilityTarget;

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
    let is_inactive = |target: &MemoryVisibilityTarget| matches!(target, MemoryVisibilityTarget::PrivateScope { scope_kind } if scope_kind == "inactive");

    let ready = control_store::load_memory_visibility_target(&db, "fact")
        .await
        .unwrap();
    assert!(!is_inactive(&ready));

    // An edited chat's memories are not served until they are rebuilt.
    sqlx::query(
        "UPDATE conversation_memory_state SET validity = 'rebuild_required' \
         WHERE conversation_id = 'chat'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let rebuilding = control_store::load_memory_visibility_target(&db, "fact")
        .await
        .unwrap();
    assert!(is_inactive(&rebuilding));
}
