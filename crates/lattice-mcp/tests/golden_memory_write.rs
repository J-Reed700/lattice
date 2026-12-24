//! Golden HTTP/MCP tests for P3 memory write-path tools (`remember` and `revise`).

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use lattice_hub::domain::{
    AcceptedChange, AuditEntry, Capability, CapabilitySet, ClientId, Cursor, EvidenceRef, FactKind,
    FactScope, Grant, GrantableSensitivity, HubError, HubResult, InstanceId, ListPage, MemoryFact,
    MemoryId, Passage, PassageQuery, Proposal, ProposalId, ProposalState, Provenance, QueueReceipt,
    RecallQuery, SearchPage, SourceRef, SourceText, TokenDigest, Trust, Validity, VaultId,
    VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{
    AuditLog, GrantStore, MemoryRecall, MemoryWriter, PassageSearch, ProvenanceLookup, ReviewQueue,
    SourceReader,
};
use lattice_hub::{Hub, MemoryWritePorts, ReadPorts};
use lattice_mcp::{
    generate_bearer_token, router, BearerTokens, OriginHostPolicy, MCP_PROTOCOL_VERSION_HEADER,
};
use serde_json::{json, Value};
use tower::ServiceExt;

struct EmptySearch;
#[async_trait]
impl PassageSearch for EmptySearch {
    async fn search(
        &self,
        _q: &PassageQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>> {
        Ok(SearchPage::ok(Vec::new()))
    }
}

struct EmptyReader;
#[async_trait]
impl SourceReader for EmptyReader {
    async fn read(
        &self,
        _at: &SourceRef,
        _cursor: Option<&Cursor>,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<SourceText>> {
        Err(HubError::NotFound)
    }
}

struct FakeRecall {
    facts: HashMap<MemoryId, MemoryFact>,
}

impl FakeRecall {
    fn with_work_fact() -> Self {
        let id = MemoryId::new("mem-work-1").unwrap();
        let fact = MemoryFact {
            id: id.clone(),
            statement: "API uses v2 pagination.".to_owned(),
            kind: FactKind::Decision,
            scope: FactScope::Space(VaultId::new("work").unwrap()),
            validity: Validity::default(),
            evidence: Vec::new(),
            provenance: sample_provenance(),
        };
        let mut facts = HashMap::new();
        facts.insert(id, fact);
        Self { facts }
    }
}

#[async_trait]
impl MemoryRecall for FakeRecall {
    async fn recall(
        &self,
        _q: &RecallQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        let items = self
            .facts
            .values()
            .filter(|f| match &f.scope {
                FactScope::Personal => scope.include_personal_memory(),
                FactScope::Space(v) => scope.vaults().contains(v),
            })
            .cloned()
            .collect();
        Ok(ListPage::new(items, None))
    }

    async fn get_by_id(
        &self,
        id: &MemoryId,
        scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>> {
        let Some(fact) = self.facts.get(id) else {
            return Ok(None);
        };
        let allowed = match &fact.scope {
            FactScope::Personal => scope.include_personal_memory(),
            FactScope::Space(v) => scope.vaults().contains(v),
        };
        Ok(allowed.then(|| fact.clone()))
    }
}

struct FakeProvenance {
    trust: Trust,
}

#[async_trait]
impl ProvenanceLookup for FakeProvenance {
    async fn trust_of(
        &self,
        _evidence: &[EvidenceRef],
        _scope: &EffectiveScope,
    ) -> HubResult<Trust> {
        Ok(self.trust)
    }
}

#[derive(Default)]
struct FakeQueue {
    by_op: Mutex<HashMap<(String, String), ProposalId>>,
}

#[async_trait]
impl ReviewQueue for FakeQueue {
    async fn enqueue(&self, proposal: Proposal) -> HubResult<QueueReceipt> {
        let key = (
            proposal.client_id.as_str().to_owned(),
            proposal.operation_id.as_str().to_owned(),
        );
        let mut guard = self.by_op.lock().unwrap();
        if let Some(existing_id) = guard.get(&key) {
            return Ok(QueueReceipt {
                proposal_id: existing_id.clone(),
                state: ProposalState::Pending,
                already_existed: true,
            });
        }
        guard.insert(key, proposal.id.clone());
        Ok(QueueReceipt {
            proposal_id: proposal.id,
            state: ProposalState::Pending,
            already_existed: false,
        })
    }
}

struct FakeWriter;

#[async_trait]
impl MemoryWriter for FakeWriter {
    async fn apply(&self, change: AcceptedChange) -> HubResult<MemoryFact> {
        Ok(MemoryFact {
            id: MemoryId::new("mem-applied-1").unwrap(),
            statement: change.statement,
            kind: change.kind,
            scope: change.scope,
            validity: change.validity,
            evidence: change.evidence,
            provenance: change.provenance,
        })
    }
}

#[derive(Default)]
struct NoopAudit;

#[async_trait]
impl AuditLog for NoopAudit {
    async fn record(&self, _entry: AuditEntry) {}
}

#[derive(Default)]
struct InMemoryGrants {
    entries: Mutex<HashMap<TokenDigest, (ClientId, Grant)>>,
}

impl InMemoryGrants {
    fn insert(&self, digest: TokenDigest, client: &str, grant: Grant) {
        self.entries
            .lock()
            .unwrap()
            .insert(digest, (ClientId::new(client).unwrap(), grant));
    }
}

#[async_trait]
impl GrantStore for InMemoryGrants {
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>> {
        Ok(self.entries.lock().unwrap().get(digest).cloned())
    }
}

fn sample_provenance() -> Provenance {
    Provenance {
        instance: InstanceId::new("inst-hub").unwrap(),
        client: None,
        trust: Trust::Owner,
        observed_at: chrono::DateTime::from_timestamp(1_766_000_000, 0).unwrap(),
    }
}

struct MemoryWriteHarness {
    app: axum::Router,
    owner_token: String,
    auto_accept_token: String,
    work_only_token: String,
    read_only_token: String,
    revise_no_recall_token: String,
}

impl MemoryWriteHarness {
    fn new(wired: bool, trust: Trust) -> Self {
        let grants = Arc::new(InMemoryGrants::default());
        let (owner_token, owner_digest) = generate_bearer_token();
        let (auto_accept_token, auto_digest) = generate_bearer_token();
        let (work_only_token, work_digest) = generate_bearer_token();
        let (read_only_token, ro_digest) = generate_bearer_token();
        let (revise_no_recall_token, rnr_digest) = generate_bearer_token();

        grants.insert(owner_digest, "owner", Grant::owner_default());
        let auto_grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::all())
            .capabilities(
                CapabilitySet::read_only()
                    .with(Capability::Propose)
                    .with(Capability::Revise),
            )
            .auto_accept_pool_memory(true)
            .build()
            .unwrap();
        grants.insert(auto_digest, "trusted-agent", auto_grant);

        let work_grant = Grant::builder()
            .read_vaults(VaultSelector::only([VaultId::new("work").unwrap()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([VaultId::new("work").unwrap()]))
            .capabilities(
                CapabilitySet::read_only()
                    .with(Capability::Propose)
                    .with(Capability::Revise),
            )
            .build()
            .unwrap();
        grants.insert(work_digest, "work-agent", work_grant);

        grants.insert(
            ro_digest,
            "reader",
            Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
        );

        let revise_no_recall_grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::all())
            .capabilities(CapabilitySet::single(Capability::Revise))
            .build()
            .unwrap();
        grants.insert(rnr_digest, "revise-only", revise_no_recall_grant);

        let mut builder = Hub::builder(
            InstanceId::new("inst-hub").unwrap(),
            ReadPorts {
                search: Arc::new(EmptySearch),
                reader: Arc::new(EmptyReader),
                recall: Arc::new(FakeRecall::with_work_fact()),
            },
            Arc::new(NoopAudit),
        );

        if wired {
            builder = builder.with_memory_writes(MemoryWritePorts {
                queue: Arc::new(FakeQueue::default()),
                provenance: Arc::new(FakeProvenance { trust }),
                writer: Some(Arc::new(FakeWriter)),
            });
        }
        let hub = builder.build();

        let auth = Arc::new(BearerTokens::new(grants as Arc<dyn GrantStore>));
        let app = router(hub, auth, OriginHostPolicy::loopback());

        Self {
            app,
            owner_token,
            auto_accept_token,
            work_only_token,
            read_only_token,
            revise_no_recall_token,
        }
    }

    async fn call_mcp(&self, token: &str, protocol_version: &str, payload: Value) -> Value {
        let req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:7420")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(MCP_PROTOCOL_VERSION_HEADER, protocol_version)
            .body(Body::from(payload.to_string()))
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }
}

#[tokio::test]
async fn tools_list_gates_remember_and_revise_with_expected_annotations() {
    let ro = MemoryWriteHarness::new(false, Trust::Owner);
    let ro_list = ro
        .call_mcp(
            &ro.owner_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .await;
    let ro_names: Vec<&str> = ro_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(ro_names, vec!["search", "read", "recall"]);

    let rw = MemoryWriteHarness::new(true, Trust::Owner);
    let rw_list = rw
        .call_mcp(
            &rw.owner_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await;
    let tools = rw_list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec!["search", "read", "recall", "remember", "revise"]
    );

    let remember = &tools[3];
    assert_eq!(remember["annotations"]["readOnlyHint"], false);
    assert_eq!(remember["annotations"]["destructiveHint"], false);
    assert_eq!(remember["annotations"]["idempotentHint"], true);
    assert_eq!(remember["annotations"]["openWorldHint"], false);
    assert!(remember["inputSchema"]["properties"]["operationId"].is_object());
    assert!(remember["inputSchema"]["properties"]["validFrom"].is_object());

    let revise = &tools[4];
    assert_eq!(revise["annotations"]["readOnlyHint"], false);
    assert_eq!(revise["annotations"]["destructiveHint"], true);
    assert_eq!(revise["annotations"]["idempotentHint"], true);
    assert_eq!(revise["annotations"]["openWorldHint"], false);
    assert!(revise["inputSchema"]["properties"]["memoryId"].is_object());
    assert!(revise["inputSchema"]["properties"]["action"].is_object());

    // Read-only client on a write-enabled hub does not see remember/revise.
    let reader_list = rw
        .call_mcp(
            &rw.read_only_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        )
        .await;
    let reader_names: Vec<&str> = reader_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(reader_names, vec!["search", "read", "recall"]);

    // Revise without Recall cannot use `revise`, so it is omitted from tools/list.
    let rnr_list = rw
        .call_mcp(
            &rw.revise_no_recall_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
        )
        .await;
    let rnr_names: Vec<&str> = rnr_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(rnr_names.is_empty());
}

#[tokio::test]
async fn remember_queued_auto_applied_idempotent_and_errors() {
    let h = MemoryWriteHarness::new(true, Trust::Owner);

    // Queued personal proposal on 2025-06-18 includes structuredContent.
    let queued_new = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-1",
                        "statement": "Prefers concise Markdown tables.",
                        "kind": "preference",
                        "scope": "personal",
                        "validFrom": "2026-12-01T00:00:00Z"
                    }
                }
            }),
        )
        .await;
    assert_eq!(queued_new["result"]["isError"], false);
    assert_eq!(
        queued_new["result"]["structuredContent"]["disposition"],
        "queued"
    );
    assert_eq!(
        queued_new["result"]["structuredContent"]["alreadyExisted"],
        false
    );
    assert_eq!(
        queued_new["result"]["structuredContent"]["queueReason"],
        "personal_scope"
    );

    // Idempotent retry on 2024-11-05 omits structuredContent and marks Already queued.
    let queued_retry = h
        .call_mcp(
            &h.owner_token,
            "2024-11-05",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-1",
                        "statement": "Prefers concise Markdown tables.",
                        "kind": "preference",
                        "scope": "personal"
                    }
                }
            }),
        )
        .await;
    assert_eq!(queued_retry["result"]["isError"], false);
    assert!(queued_retry["result"].get("structuredContent").is_none());
    assert!(queued_retry["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Already queued"));

    // Auto-applied trusted, evidenced space fact.
    let applied = h
        .call_mcp(
            &h.auto_accept_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-auto-1",
                        "statement": "Build uses rustc 1.100.0.",
                        "kind": "constraint",
                        "scope": "space",
                        "vault": "work",
                        "evidence": [{ "documentId": "doc-1", "passageId": "p-1" }]
                    }
                }
            }),
        )
        .await;
    assert_eq!(applied["result"]["isError"], false);
    assert_eq!(
        applied["result"]["structuredContent"]["disposition"],
        "applied"
    );
    assert_eq!(
        applied["result"]["structuredContent"]["fact"]["id"],
        "mem-applied-1"
    );

    // Missing Propose capability -> isError: true, code: forbidden_capability.
    let fc = h
        .call_mcp(
            &h.read_only_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-ro",
                        "statement": "Nope",
                        "kind": "decision",
                        "scope": "personal"
                    }
                }
            }),
        )
        .await;
    assert_eq!(fc["result"]["isError"], true);
    assert_eq!(
        fc["result"]["structuredContent"]["code"],
        "forbidden_capability"
    );

    // Forbidden vault -> isError: true, code: forbidden_vault.
    let fv = h
        .call_mcp(
            &h.work_only_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-fv",
                        "statement": "Out of scope",
                        "kind": "decision",
                        "scope": "space",
                        "vault": "finance"
                    }
                }
            }),
        )
        .await;
    assert_eq!(fv["result"]["isError"], true);
    assert_eq!(fv["result"]["structuredContent"]["code"], "forbidden_vault");

    // Invalid scope/vault combinations -> JSON-RPC -32602.
    let bad_personal = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-bad-1",
                        "statement": "Bad",
                        "kind": "decision",
                        "scope": "personal",
                        "vault": "work"
                    }
                }
            }),
        )
        .await;
    assert_eq!(bad_personal["error"]["code"], -32602);

    let bad_space = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-bad-2",
                        "statement": "Bad",
                        "kind": "decision",
                        "scope": "space"
                    }
                }
            }),
        )
        .await;
    assert_eq!(bad_space["error"]["code"], -32602);

    // Trust::Client evidence MUST queue for review (only Trust::Owner evidence may auto-apply).
    let client_trust = MemoryWriteHarness::new(true, Trust::Client);
    let queued_client = client_trust
        .call_mcp(
            &client_trust.auto_accept_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-client-trust-1",
                        "statement": "Should NOT auto-apply from client-trust evidence.",
                        "kind": "constraint",
                        "scope": "space",
                        "vault": "work",
                        "evidence": [{ "documentId": "doc-client-1", "passageId": "p-1" }]
                    }
                }
            }),
        )
        .await;
    assert_eq!(queued_client["result"]["isError"], false);
    assert_eq!(
        queued_client["result"]["structuredContent"]["disposition"],
        "queued"
    );
    assert_eq!(
        queued_client["result"]["structuredContent"]["queueReason"],
        "untrusted_evidence"
    );

    // Spoofing originInstance is rejected by deny_unknown_fields -> JSON-RPC -32602.
    let spoofed = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "remember",
                    "arguments": {
                        "operationId": "op-spoof",
                        "statement": "Spoof attempt",
                        "kind": "decision",
                        "scope": "personal",
                        "originInstance": "forged-instance"
                    }
                }
            }),
        )
        .await;
    assert_eq!(spoofed["error"]["code"], -32602);
}

#[tokio::test]
async fn revise_correct_forget_verify_not_found_invalid_and_unwired() {
    let h = MemoryWriteHarness::new(true, Trust::Client);

    let correct = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-1",
                        "memoryId": "mem-work-1",
                        "action": "correct",
                        "statement": "API uses v3 cursor pagination.",
                        "reason": "Updated in ADR-12"
                    }
                }
            }),
        )
        .await;
    assert_eq!(correct["result"]["isError"], false);
    assert_eq!(
        correct["result"]["structuredContent"]["disposition"],
        "queued"
    );
    assert_eq!(
        correct["result"]["structuredContent"]["queueReason"],
        "revision_requires_review"
    );

    let forget = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-2",
                        "memoryId": "mem-work-1",
                        "action": "forget"
                    }
                }
            }),
        )
        .await;
    assert_eq!(forget["result"]["isError"], false);

    let verify = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-3",
                        "memoryId": "mem-work-1",
                        "action": "verify"
                    }
                }
            }),
        )
        .await;
    assert_eq!(verify["result"]["isError"], false);

    // Out-of-scope / nonexistent memory ID -> not_found (no existence oracle).
    let missing = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-4",
                        "memoryId": "mem-secret-999",
                        "action": "forget"
                    }
                }
            }),
        )
        .await;
    assert_eq!(missing["result"]["isError"], true);
    assert_eq!(missing["result"]["structuredContent"]["code"], "not_found");

    // Invalid action/statement combos -> JSON-RPC -32602.
    let bad_correct = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-bad-1",
                        "memoryId": "mem-work-1",
                        "action": "correct"
                    }
                }
            }),
        )
        .await;
    assert_eq!(bad_correct["error"]["code"], -32602);

    let bad_forget = h
        .call_mcp(
            &h.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-bad-2",
                        "memoryId": "mem-work-1",
                        "action": "forget",
                        "statement": "unexpected"
                    }
                }
            }),
        )
        .await;
    assert_eq!(bad_forget["error"]["code"], -32602);

    // Revise requires Recall in addition to Revise.
    let no_recall = h
        .call_mcp(
            &h.revise_no_recall_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-no-recall",
                        "memoryId": "mem-work-1",
                        "action": "verify"
                    }
                }
            }),
        )
        .await;
    assert_eq!(no_recall["result"]["isError"], true);
    assert_eq!(
        no_recall["result"]["structuredContent"]["code"],
        "forbidden_capability"
    );

    // Unwired hub -> feature_disabled.
    let unwired = MemoryWriteHarness::new(false, Trust::Owner);
    let disabled = unwired
        .call_mcp(
            &unwired.owner_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "revise",
                    "arguments": {
                        "operationId": "rev-off",
                        "memoryId": "mem-work-1",
                        "action": "verify"
                    }
                }
            }),
        )
        .await;
    assert_eq!(disabled["result"]["isError"], true);
    assert_eq!(
        disabled["result"]["structuredContent"]["code"],
        "feature_disabled"
    );
}
