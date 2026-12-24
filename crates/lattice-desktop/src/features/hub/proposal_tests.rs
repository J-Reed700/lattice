//! Integration tests for Memory Hub P3:
//! - Atomic concurrent/retried `accept_proposal` -> ledger commit (§7.1)
//! - `Revise` (`correct`, `forget`, `verify`) atomic commits + oracle-free `NotFound`
//! - Fail-closed `SqlProvenanceLookup` (missing/out-of-scope/web/untrusted vs owner)
//! - End-to-end `ProposeMemory` queuing vs `auto_accept_pool_memory` + retry idempotency
//! - Full loopback spoke `MemoryForwarding` (`SpokeHttpClient::remember` + durable
//!   `hub.memory_forward` job -> `hub_proposals` -> `accept_proposal` -> `Hub::recall`)

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardJobHandler, HubMemoryForwardingService,
};
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_writer::SqlMemoryWriter;
use crate::features::hub::provenance_lookup::SqlProvenanceLookup;
use crate::features::hub::repository::{grant_store, proposal_store, spoke_store};
use crate::features::hub::review_queue::SqlReviewQueue;
use crate::features::hub::source_reader::HubSourceReader;
use crate::features::hub::spoke_client::SpokeHttpClient;
use crate::features::hub::uplink::SpokeTokenProvider;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus};
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    Capability, CapabilitySet, ClientId, EvidenceRef, FactKind, FactScope, Grant,
    GrantableSensitivity, HubError, InstanceId, MemoryId, OperationId, PassageId, PassageQuery,
    Principal, Proposal, ProposalDisposition, ProposalId, ProposalPayload, ProposalState,
    ProposeRequest, Provenance, QueueReason, RecallQuery, ReviseRequest, RevisionAction,
    SearchPage, Sensitivity, Trust, Validity, VaultId, VaultSelector,
};
use lattice_hub::policy::{EffectiveScope, Policy, Recall};
use lattice_hub::ports::{AuditLog, PassageSearch, ProvenanceLookup};
use lattice_hub::{Hub, HubSettings, MemoryWritePorts, ReadPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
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

async fn insert_doc(
    pool: &SqlitePool,
    doc_id: &str,
    space_id: &str,
    source_type: &str,
    trust: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, source_type, owner_conversation_id) \
         VALUES (?, ?, 'doc.md', 42, '2026-12-01T00:00:00Z', ?, ?, NULL)",
    )
    .bind(doc_id)
    .bind(format!("/files/{doc_id}.md"))
    .bind(format!("{doc_id:0<64}"))
    .bind(source_type)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)")
        .bind(doc_id)
        .bind(space_id)
        .execute(pool)
        .await
        .unwrap();
    if let Some(trust_val) = trust {
        sqlx::query(
            "INSERT INTO document_provenance (document_id, instance_id, client_id, trust, observed_at) \
             VALUES (?, 'hub-test', NULL, ?, '2026-12-01T00:00:00Z')",
        )
        .bind(doc_id)
        .bind(trust_val)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn register_client(database: &Database, name: &str, grant: &Grant) -> (ClientId, String) {
    let created = grant_store::create_client(database, name, grant)
        .await
        .unwrap();
    (created.id, created.token)
}

fn build_write_hub(database: Database, instance_id: InstanceId) -> (Hub, BatchedAuditLog) {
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
            recall: Arc::new(HubMemoryRecall::new(database.clone(), instance_id.clone())),
        },
        Arc::new(audit.clone()) as Arc<dyn AuditLog>,
    )
    .settings(HubSettings::default())
    .with_memory_writes(MemoryWritePorts {
        queue: Arc::new(SqlReviewQueue::new(database.clone())),
        provenance: Arc::new(SqlProvenanceLookup::new(
            database.clone(),
            Sensitivity::Personal,
        )),
        writer: Some(Arc::new(SqlMemoryWriter::new(database, instance_id))),
    })
    .build();
    (hub, audit)
}

#[tokio::test]
async fn accept_proposal_is_atomic_and_idempotent_under_concurrent_calls() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_notes", "Notes", "personal").await;

    let grant = Grant::builder()
        .write_vaults(VaultSelector::only([VaultId::new("sp_notes").unwrap()]))
        .capabilities(CapabilitySet::single(Capability::Propose))
        .build()
        .unwrap();
    let (client_id, _tok) = register_client(&database, "spoke-1", &grant).await;

    let proposal = Proposal {
        id: ProposalId::new("prop_atomic_1").unwrap(),
        client_id: client_id.clone(),
        operation_id: OperationId::new("op_atomic_1").unwrap(),
        payload: ProposalPayload::Remember {
            statement: "Use strict SQLite transactions".into(),
            kind: FactKind::Decision,
            scope: FactScope::Space(VaultId::new("sp_notes").unwrap()),
            validity: Validity::default(),
            evidence: Vec::new(),
        },
        provenance: Provenance {
            instance: InstanceId::new("spoke-mac").unwrap(),
            client: Some(client_id),
            trust: Trust::Owner,
            observed_at: chrono::Utc::now(),
        },
        evidence_trust: Trust::Untrusted,
        state: ProposalState::Pending,
        created_at: chrono::Utc::now(),
        decided_at: None,
    };

    let first_q = proposal_store::enqueue_proposal(&database, &proposal)
        .await
        .unwrap();
    assert!(!first_q.already_existed);

    // Retry with same (client_id, operation_id) must be idempotent.
    let second_q = proposal_store::enqueue_proposal(&database, &proposal)
        .await
        .unwrap();
    assert!(second_q.already_existed);
    assert_eq!(second_q.proposal_id, first_q.proposal_id);

    // Fire 4 concurrent accepts — exactly ONE must commit the ledger row.
    let mut handles = Vec::new();
    for _ in 0..4 {
        let db_clone = database.clone();
        handles.push(tokio::spawn(async move {
            proposal_store::accept_proposal(&db_clone, "prop_atomic_1").await
        }));
    }
    let mut applied_count = 0usize;
    let mut already_count = 0usize;
    for handle in handles {
        let decision = handle.await.unwrap().unwrap();
        assert_eq!(decision.state, "accepted");
        if decision.already_decided {
            already_count += 1;
        } else {
            applied_count += 1;
            assert!(decision.memory_id.is_some());
        }
    }
    assert_eq!(applied_count, 1);
    assert_eq!(already_count, 3);

    let ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_items WHERE label = 'Use strict SQLite transactions'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ledger_count, 1);
}

#[tokio::test]
async fn provenance_lookup_fails_closed_across_scope_and_trust_levels() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_space(&pool, "sp_secret", "Secret", "restricted").await;

    insert_doc(&pool, "doc_owner", "sp_work", "local", Some("owner")).await;
    insert_doc(&pool, "doc_client", "sp_work", "local", Some("client")).await;
    insert_doc(
        &pool,
        "doc_untrusted",
        "sp_work",
        "local",
        Some("untrusted"),
    )
    .await;
    insert_doc(&pool, "doc_no_prov", "sp_work", "local", None).await;
    insert_doc(&pool, "doc_web_no_prov", "sp_work", "web", None).await;
    insert_doc(&pool, "doc_restricted", "sp_secret", "local", Some("owner")).await;

    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .capabilities(CapabilitySet::single(Capability::Recall))
        .build()
        .unwrap();
    let scope = Policy::new()
        .permit::<Recall>(
            &Principal::from_authenticated(ClientId::new("c1").unwrap(), grant),
            &VaultSelector::All,
        )
        .unwrap()
        .scope()
        .clone();
    let lookup = SqlProvenanceLookup::new(database, Sensitivity::Personal);

    let cite = |id: &str| EvidenceRef {
        document_id: id.to_owned(),
        passage_id: None,
        quote: None,
    };

    assert_eq!(
        lookup.trust_of(&[], &scope).await.unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup.trust_of(&[cite("doc_owner")], &scope).await.unwrap(),
        Trust::Owner
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_owner"), cite("doc_client")], &scope)
            .await
            .unwrap(),
        Trust::Client
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_owner"), cite("doc_untrusted")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_no_prov")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_web_no_prov")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_restricted")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_missing")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
}

#[tokio::test]
async fn propose_revise_accept_and_auto_apply_enforce_all_p3_invariants() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_space(&pool, "sp_secret", "Secret", "restricted").await;
    insert_doc(&pool, "doc_trusted", "sp_work", "local", Some("owner")).await;
    insert_doc(&pool, "doc_bad", "sp_work", "local", Some("untrusted")).await;

    let instance_id = InstanceId::new("hub-p3").unwrap();
    let (hub, audit) = build_write_hub(database.clone(), instance_id);

    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .write_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .auto_accept_pool_memory(true)
        .capabilities(
            CapabilitySet::single(Capability::Recall)
                .with(Capability::Propose)
                .with(Capability::Revise),
        )
        .build()
        .unwrap();
    let (client_id, _tok) = register_client(&database, "builder", &grant).await;
    let principal = Principal::from_authenticated(client_id, grant);

    // 1. Empty evidence queues even when auto_accept_pool_memory = true.
    let empty_req = ProposeRequest::new(
        OperationId::new("op_empty").unwrap(),
        "Decision without evidence",
        FactKind::Decision,
        FactScope::Space(VaultId::new("sp_work").unwrap()),
        Validity::default(),
        Vec::new(),
    )
    .unwrap();
    let empty_res = hub.propose(&principal, empty_req).await.unwrap();
    assert_eq!(empty_res.queue_reason, Some(QueueReason::EmptyEvidence));

    // 2. Untrusted evidence queues even when auto_accept_pool_memory = true.
    let bad_req = ProposeRequest::new(
        OperationId::new("op_bad").unwrap(),
        "Poisoned claim",
        FactKind::Decision,
        FactScope::Space(VaultId::new("sp_work").unwrap()),
        Validity::default(),
        vec![EvidenceRef {
            document_id: "doc_bad".into(),
            passage_id: None,
            quote: None,
        }],
    )
    .unwrap();
    let bad_res = hub.propose(&principal, bad_req).await.unwrap();
    assert_eq!(bad_res.queue_reason, Some(QueueReason::UntrustedEvidence));

    // 3. Trusted, evidenced space decision auto-applies AND retries idempotently.
    let ok_req = ProposeRequest::new(
        OperationId::new("op_auto").unwrap(),
        "Deploy behind Tailscale",
        FactKind::Decision,
        FactScope::Space(VaultId::new("sp_work").unwrap()),
        Validity::default(),
        vec![EvidenceRef {
            document_id: "doc_trusted".into(),
            passage_id: None,
            quote: Some("Use Tailscale".into()),
        }],
    )
    .unwrap();
    let first = hub.propose(&principal, ok_req.clone()).await.unwrap();
    let fact_id = match first.disposition {
        ProposalDisposition::Applied { fact } => fact.id,
        other => panic!("expected auto-apply, got {other:?}"),
    };
    let origin_op: String =
        sqlx::query_scalar("SELECT operation_id FROM hub_memory_origins WHERE item_id = ?")
            .bind(fact_id.as_str())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(origin_op, "op_auto");
    let retry = hub.propose(&principal, ok_req).await.unwrap();
    match retry.disposition {
        ProposalDisposition::Applied { fact } => assert_eq!(fact.id, fact_id),
        other => panic!("expected idempotent auto-apply retry, got {other:?}"),
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_items WHERE label = 'Deploy behind Tailscale'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);

    // 4. Out-of-scope revise returns NotFound without queuing a proposal.
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv_secret', 'Secret', 'sp_secret', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, memory_revision, validity, schema_version) \
         VALUES ('conv_secret', 0, 'ready', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_items (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
         VALUES ('mem_secret', 'conv_secret', 'decision', 'Top secret', 1, 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key) \
         VALUES ('mem_secret', 'space', 'sp_secret')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let bad_revise = ReviseRequest::new(
        OperationId::new("op_rev_secret").unwrap(),
        MemoryId::new("mem_secret").unwrap(),
        RevisionAction::Forget,
        None,
        Vec::new(),
    )
    .unwrap();
    assert!(matches!(
        hub.revise(&principal, bad_revise).await,
        Err(HubError::NotFound)
    ));

    // 5. In-scope revise (correct, verify, forget) queues and commits atomically on accept.
    let correct_req = ReviseRequest::new(
        OperationId::new("op_rev_correct").unwrap(),
        fact_id.clone(),
        RevisionAction::correct("Deploy behind Tailscale Funnel").unwrap(),
        Some("Updated rollout".into()),
        Vec::new(),
    )
    .unwrap();
    let correct_res = hub.revise(&principal, correct_req).await.unwrap();
    let correct_pid = match correct_res.disposition {
        ProposalDisposition::Queued { proposal_id, .. } => proposal_id,
        other => panic!("expected queued revision, got {other:?}"),
    };
    let correct_decision = proposal_store::accept_proposal(&database, correct_pid.as_str())
        .await
        .unwrap();
    assert!(!correct_decision.already_decided);
    let corrected_id = correct_decision.memory_id.unwrap();

    let old_state: String =
        sqlx::query_scalar("SELECT state FROM conversation_memory_items WHERE id = ?")
            .bind(fact_id.as_str())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(old_state, "superseded");

    let verify_req = ReviseRequest::new(
        OperationId::new("op_rev_verify").unwrap(),
        MemoryId::new(corrected_id.clone()).unwrap(),
        RevisionAction::Verify,
        None,
        Vec::new(),
    )
    .unwrap();
    let verify_pid = match hub
        .revise(&principal, verify_req)
        .await
        .unwrap()
        .disposition
    {
        ProposalDisposition::Queued { proposal_id, .. } => proposal_id,
        other => panic!("expected queued verify, got {other:?}"),
    };
    proposal_store::accept_proposal(&database, verify_pid.as_str())
        .await
        .unwrap();
    let verified_at: Option<String> = sqlx::query_scalar(
        "SELECT verified_at FROM conversation_memory_attributes WHERE item_id = ?",
    )
    .bind(&corrected_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(verified_at.is_some());

    let forget_req = ReviseRequest::new(
        OperationId::new("op_rev_forget").unwrap(),
        MemoryId::new(corrected_id.clone()).unwrap(),
        RevisionAction::Forget,
        None,
        Vec::new(),
    )
    .unwrap();
    let forget_pid = match hub
        .revise(&principal, forget_req)
        .await
        .unwrap()
        .disposition
    {
        ProposalDisposition::Queued { proposal_id, .. } => proposal_id,
        other => panic!("expected queued forget, got {other:?}"),
    };
    proposal_store::accept_proposal(&database, forget_pid.as_str())
        .await
        .unwrap();
    let forgotten: i64 = sqlx::query_scalar(
        "SELECT forgotten FROM conversation_memory_attributes WHERE item_id = ?",
    )
    .bind(&corrected_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(forgotten, 1);

    // 6. Verify/Forget on an already-forgotten item returns NotFound without mutating it.
    let mut tx = database.begin_write().await.unwrap();
    let verify_forgotten =
        crate::features::hub::repository::ledger_apply::apply_knowledge_command_tx(
            &mut tx,
            &lattice_core::domain::knowledge_command::KnowledgeCommand::Verify {
                memory_id: corrected_id.clone(),
            },
            "2026-12-20T00:00:00Z",
            None,
        )
        .await;
    assert!(matches!(verify_forgotten, Err(HubError::NotFound)));
    drop(tx);

    // 7. `EstablishedFact` auto-applies cleanly and `valid_from == valid_until` fails closed.
    let est_req = ProposeRequest::new(
        OperationId::new("op_est").unwrap(),
        "Service uses WAL mode",
        FactKind::EstablishedFact,
        FactScope::Space(VaultId::new("sp_work").unwrap()),
        Validity::default(),
        vec![EvidenceRef {
            document_id: "doc_trusted".into(),
            passage_id: None,
            quote: None,
        }],
    )
    .unwrap();
    assert!(matches!(
        hub.propose(&principal, est_req).await.unwrap().disposition,
        ProposalDisposition::Applied { .. }
    ));

    let same_ts = "2026-12-20T12:00:00Z";
    let mut eq_tx = database.begin_write().await.unwrap();
    let eq_err = crate::features::hub::repository::ledger_apply::apply_knowledge_command_tx(
        &mut eq_tx,
        &lattice_core::domain::knowledge_command::KnowledgeCommand::Remember {
            text: "Equal validity bounds".into(),
            kind: lattice_core::domain::knowledge_command::KnowledgeKind::Decision,
            scope: lattice_core::domain::knowledge_command::KnowledgeScope::Space("sp_work".into()),
            valid_from: Some(same_ts.into()),
            valid_until: Some(same_ts.into()),
        },
        same_ts,
        None,
    )
    .await;
    assert!(matches!(eq_err, Err(HubError::InvalidQuery(_))));
    drop(eq_tx);

    // 8. `next_message_sequence` stays strictly ahead of max inserted sequence.
    let (next_seq, max_seq): (i64, i64) = sqlx::query_as(
        "SELECT c.next_message_sequence, COALESCE(MAX(m.sequence), 0) \
         FROM conversations c \
         LEFT JOIN conversation_messages m ON m.conversation_id = c.id \
         WHERE c.id = 'hub_inbox:sp_work' \
         GROUP BY c.id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        next_seq > max_seq,
        "next_seq={next_seq} must exceed max_seq={max_seq}"
    );

    audit.shutdown().await;
}

#[tokio::test]
async fn spoke_memory_forwarding_round_trips_through_proposal_queue_to_recall() {
    // Hub setup + loopback HTTP server
    let (hub_db, hub_pool) = db().await;
    insert_space(&hub_pool, "sp_work", "Work", "personal").await;
    let spoke_grant = Grant::builder()
        .write_vaults(VaultSelector::all())
        .capabilities(CapabilitySet::single(Capability::Propose))
        .build()
        .unwrap();
    let (_spoke_client_id, spoke_token) = register_client(&hub_db, "mac-spoke", &spoke_grant).await;

    let (hub, audit) = build_write_hub(hub_db.clone(), InstanceId::new("hub-fwd").unwrap());
    let auth: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(Arc::new(
        grant_store::SqlGrantStore::new(hub_db.clone()),
    )));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            lattice_mcp::router(hub.clone(), auth, OriginHostPolicy::loopback()),
        )
        .await;
    });

    // Spoke setup with MemoryForwarding::ProposeToHub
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
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv_spoke', 'Spoke Chat', 'sp_work', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_items (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
         VALUES ('mem_spoke_1', 'conv_spoke', 'preference', 'Prefers dark theme', 1, 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key) \
         VALUES ('mem_spoke_1', 'personal', NULL)",
    )
    .execute(&spoke_pool)
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(50));
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        spoke_db.clone(),
        InstanceId::new("spoke-mac").unwrap(),
        Arc::new(StaticToken(Zeroizing::new(spoke_token.clone()))),
    ));
    let reg = handler.registration();
    jobs.register(&reg.kind, reg.handler, reg.config)
        .await
        .unwrap();

    let service = HubMemoryForwardingService::new(spoke_db, Arc::clone(&jobs));
    let job_id = service
        .enqueue_if_configured("mem_spoke_1")
        .await
        .unwrap()
        .expect("memory forward job should be enqueued");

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
    assert!(finished, "hub.memory_forward job did not complete in time");

    // Verify proposal landed in hub_proposals and accept it atomically.
    let pending = proposal_store::list_proposals(&hub_db, Some("pending"), None)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].statement.as_deref(), Some("Prefers dark theme"));
    assert_eq!(pending[0].scope.as_deref(), Some("personal"));
    assert_eq!(pending[0].evidence_trust, "untrusted");

    let decision = proposal_store::accept_proposal(&hub_db, &pending[0].id)
        .await
        .unwrap();
    assert!(!decision.already_decided);
    assert_eq!(decision.state, "accepted");

    // Verify direct SpokeHttpClient::remember retry is idempotent.
    let direct_client = SpokeHttpClient::new(
        Url::parse(&format!("http://{addr}")).unwrap(),
        Zeroizing::new(spoke_token),
    )
    .unwrap();
    let retry_req = ProposeRequest::new(
        OperationId::new("spoke:spoke-mac:mem:mem_spoke_1").unwrap(),
        "Prefers dark theme",
        FactKind::Preference,
        FactScope::Personal,
        Validity::default(),
        Vec::new(),
    )
    .unwrap();
    let retry_res = direct_client.remember(&retry_req).await.unwrap();
    assert!(retry_res.already_existed);
    assert_eq!(
        retry_res.proposal_id.as_deref(),
        Some(pending[0].id.as_str())
    );

    // Accepted personal fact is now visible via Hub::recall with include_personal_memory.
    let reader_grant = Grant::builder()
        .read_vaults(VaultSelector::all())
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .include_personal_memory(true)
        .capabilities(CapabilitySet::single(Capability::Recall))
        .build()
        .unwrap();
    let reader_scope = Policy::new()
        .permit::<Recall>(
            &Principal::from_authenticated(ClientId::new("reader").unwrap(), reader_grant),
            &VaultSelector::All,
        )
        .unwrap()
        .scope()
        .clone();
    let recall = HubMemoryRecall::new(hub_db, InstanceId::new("hub-fwd").unwrap());
    let recalled = lattice_hub::ports::MemoryRecall::recall(
        &recall,
        &RecallQuery::new(VaultSelector::all()),
        &reader_scope,
    )
    .await
    .unwrap();
    assert!(recalled
        .items
        .iter()
        .any(|f| f.statement == "Prefers dark theme"));

    let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hub_proposals")
        .fetch_one(&hub_pool)
        .await
        .unwrap();
    assert_eq!(row_count, 1);

    let origin_op: String =
        sqlx::query_scalar("SELECT operation_id FROM hub_memory_origins WHERE item_id = ?")
            .bind(decision.memory_id.unwrap())
            .fetch_one(&hub_pool)
            .await
            .unwrap();
    assert_eq!(origin_op, "spoke:spoke-mac:mem:mem_spoke_1");

    let forwarded_op: String = sqlx::query_scalar(
        "SELECT operation_id FROM hub_forwarded_memories WHERE local_memory_id = 'mem_spoke_1'",
    )
    .fetch_one(&spoke_pool)
    .await
    .unwrap();
    assert_eq!(forwarded_op, "spoke:spoke-mac:mem:mem_spoke_1");

    jobs.close();
    jobs.drain().await;
    server.abort();
    audit.shutdown().await;
}

#[tokio::test]
async fn list_proposals_page_keyset_paginates_and_counts_total_pending() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    let grant = Grant::builder()
        .write_vaults(VaultSelector::all())
        .capabilities(CapabilitySet::single(Capability::Propose))
        .build()
        .unwrap();
    let (client_id, _) = register_client(&database, "pager", &grant).await;

    for i in 0..3 {
        let proposal = Proposal {
            id: ProposalId::new(format!("prop_p_{i}")).unwrap(),
            client_id: client_id.clone(),
            operation_id: OperationId::new(format!("op_p_{i}")).unwrap(),
            payload: ProposalPayload::Remember {
                statement: format!("Fact {i}"),
                kind: FactKind::UserFact,
                scope: FactScope::Personal,
                validity: Validity::default(),
                evidence: Vec::new(),
            },
            provenance: Provenance {
                instance: InstanceId::new("hub-p").unwrap(),
                client: Some(client_id.clone()),
                trust: Trust::Client,
                observed_at: chrono::Utc::now(),
            },
            evidence_trust: Trust::Untrusted,
            state: ProposalState::Pending,
            created_at: chrono::Utc::now(),
            decided_at: None,
        };
        proposal_store::enqueue_proposal(&database, &proposal)
            .await
            .unwrap();
    }

    let page1 = proposal_store::list_proposals_page(&database, Some("pending"), Some(2), None)
        .await
        .unwrap();
    assert_eq!(page1.total_pending, 3);
    assert_eq!(page1.items.len(), 2);
    let cursor = page1.next_cursor.expect("expected next_cursor");

    let page2 =
        proposal_store::list_proposals_page(&database, Some("pending"), Some(2), Some(&cursor))
            .await
            .unwrap();
    assert_eq!(page2.total_pending, 3);
    assert_eq!(page2.items.len(), 1);
    assert!(page2.next_cursor.is_none());

    let mut ids: Vec<&str> = page1
        .items
        .iter()
        .chain(page2.items.iter())
        .map(|p| p.id.as_str())
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["prop_p_0", "prop_p_1", "prop_p_2"]);
}

#[tokio::test]
async fn provenance_lookup_validates_passage_id_against_text_chunks() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_space(&pool, "sp_secret", "Secret", "restricted").await;

    insert_doc(&pool, "doc_owner", "sp_work", "local", Some("owner")).await;
    insert_doc(&pool, "doc_client", "sp_work", "local", Some("client")).await;
    insert_doc(&pool, "doc_restricted", "sp_secret", "local", Some("owner")).await;

    for (chunk_id, doc_id) in [
        ("chunk_owner_0", "doc_owner"),
        ("chunk_client_0", "doc_client"),
        ("chunk_secret_0", "doc_restricted"),
    ] {
        sqlx::query(
            "INSERT INTO text_chunks (id, document_id, content, chunk_index) \
             VALUES (?, ?, 'passage body', 0)",
        )
        .bind(chunk_id)
        .bind(doc_id)
        .execute(&pool)
        .await
        .unwrap();
    }

    let grant = Grant::builder()
        .read_vaults(VaultSelector::only([VaultId::new("sp_work").unwrap()]))
        .read_ceiling(Some(GrantableSensitivity::PERSONAL))
        .capabilities(CapabilitySet::single(Capability::Recall))
        .build()
        .unwrap();
    let scope = Policy::new()
        .permit::<Recall>(
            &Principal::from_authenticated(ClientId::new("c1").unwrap(), grant),
            &VaultSelector::All,
        )
        .unwrap()
        .scope()
        .clone();
    let lookup = SqlProvenanceLookup::new(database, Sensitivity::Personal);

    let cite = |doc_id: &str, passage_id: &str| EvidenceRef {
        document_id: doc_id.to_owned(),
        passage_id: Some(PassageId::new(passage_id).unwrap()),
        quote: None,
    };

    // Valid passage_id belonging to an in-scope document resolves its provenance trust.
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_owner", "chunk_owner_0")], &scope)
            .await
            .unwrap(),
        Trust::Owner
    );
    assert_eq!(
        lookup
            .trust_of(
                &[
                    cite("doc_owner", "chunk_owner_0"),
                    cite("doc_client", "chunk_client_0"),
                ],
                &scope
            )
            .await
            .unwrap(),
        Trust::Client
    );

    // Mismatched document_id / passage_id and unknown passage_id fail closed to Untrusted.
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_owner", "chunk_client_0")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_owner", "chunk_missing")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );

    // Out-of-scope document with a valid passage_id still fails closed to Untrusted.
    assert_eq!(
        lookup
            .trust_of(&[cite("doc_restricted", "chunk_secret_0")], &scope)
            .await
            .unwrap(),
        Trust::Untrusted
    );
}
