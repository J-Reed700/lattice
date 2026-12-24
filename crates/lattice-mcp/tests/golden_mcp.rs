//! Golden HTTP/JSON-RPC tests for `lattice-mcp` using `tower::ServiceExt::oneshot`.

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
    AuditEntry, Capability, CapabilitySet, ClientId, Cursor, Degradation, DocumentRef, FactKind,
    FactScope, Grant, GrantableSensitivity, HubError, HubResult, InstanceId, ListPage, Locator,
    MemoryFact, MemoryId, Passage, PassageId, PassageQuery, Provenance, RecallQuery, SearchPage,
    SourceRef, SourceText, TokenDigest, Trust, Validity, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{AuditLog, GrantStore, MemoryRecall, PassageSearch, SourceReader};
use lattice_hub::{Hub, ReadPorts};
use lattice_mcp::{
    generate_bearer_token, router, BearerTokens, OriginHostPolicy, MCP_PROTOCOL_VERSION_HEADER,
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[derive(Default)]
struct FakeSearch {
    degraded: bool,
}

#[async_trait]
impl PassageSearch for FakeSearch {
    async fn search(
        &self,
        q: &PassageQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>> {
        let passage = Passage {
            id: PassageId::new("passage-1").unwrap(),
            document: DocumentRef {
                id: "doc-1".to_owned(),
                title: "Notes on Memory".to_owned(),
                path_or_url: Some("/notes/memory.md".to_owned()),
            },
            locator: Locator {
                page: Some(2),
                section: Some("Architecture".to_owned()),
                char_start: Some(10),
                char_end: Some(42),
            },
            text: format!("Match for: {}", q.query),
            score: 0.912,
            vaults: vec![VaultId::new("work").unwrap()],
            provenance: sample_provenance(),
        };
        if self.degraded {
            Ok(SearchPage::degraded(
                vec![passage],
                Degradation::EmbeddingsUnavailable,
            ))
        } else {
            Ok(SearchPage::ok(vec![passage]))
        }
    }
}

struct FakeReader;

#[async_trait]
impl SourceReader for FakeReader {
    async fn read(
        &self,
        at: &SourceRef,
        _cursor: Option<&Cursor>,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<SourceText>> {
        match at {
            SourceRef::Passage(pid) if pid.as_str() == "passage-1" => Ok(ListPage::new(
                vec![SourceText {
                    id: pid.clone(),
                    document: DocumentRef {
                        id: "doc-1".to_owned(),
                        title: "Notes on Memory".to_owned(),
                        path_or_url: None,
                    },
                    locator: Locator {
                        page: Some(2),
                        ..Locator::default()
                    },
                    text: "Full passage body.".to_owned(),
                    vaults: vec![VaultId::new("work").unwrap()],
                    provenance: sample_provenance(),
                }],
                None,
            )),
            _ => Err(HubError::NotFound),
        }
    }
}

struct FakeRecall;

#[async_trait]
impl MemoryRecall for FakeRecall {
    async fn recall(
        &self,
        q: &RecallQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        if q.cursor.as_ref().map(Cursor::as_str) == Some("bad-cursor") {
            return Err(HubError::InvalidCursor);
        }
        Ok(ListPage::new(
            vec![MemoryFact {
                id: MemoryId::new("mem-1").unwrap(),
                statement: "Prefers Rust over Go for core services.".to_owned(),
                kind: FactKind::Preference,
                scope: FactScope::Personal,
                validity: Validity::default(),
                evidence: Vec::new(),
                provenance: sample_provenance(),
            }],
            Some(Cursor::new("page-2").unwrap()),
        ))
    }

    async fn get_by_id(
        &self,
        _id: &MemoryId,
        _scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>> {
        Ok(None)
    }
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

    fn revoke(&self, digest: &TokenDigest) {
        self.entries.lock().unwrap().remove(digest);
    }
}

#[async_trait]
impl GrantStore for InMemoryGrants {
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>> {
        Ok(self.entries.lock().unwrap().get(digest).cloned())
    }
}

#[derive(Default)]
struct NoopAudit;

#[async_trait]
impl AuditLog for NoopAudit {
    async fn record(&self, _entry: AuditEntry) {}
}

fn sample_provenance() -> Provenance {
    Provenance {
        instance: InstanceId::new("inst-1").unwrap(),
        client: None,
        trust: Trust::Owner,
        observed_at: chrono::DateTime::from_timestamp(1_766_000_000, 0).unwrap(),
    }
}

struct TestHarness {
    app: axum::Router,
    grants: Arc<InMemoryGrants>,
    full_token: String,
    full_digest: TokenDigest,
    work_only_token: String,
    no_search_token: String,
}

impl TestHarness {
    fn new(degraded: bool, security: OriginHostPolicy) -> Self {
        let grants = Arc::new(InMemoryGrants::default());
        let (full_token, full_digest) = generate_bearer_token();
        let (work_only_token, work_digest) = generate_bearer_token();
        let (no_search_token, no_search_digest) = generate_bearer_token();

        grants.insert(
            full_digest,
            "claude",
            Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
        );
        grants.insert(
            work_digest,
            "scoped-agent",
            Grant::read_only(
                VaultSelector::only([VaultId::new("work").unwrap()]),
                GrantableSensitivity::PERSONAL,
            ),
        );
        let no_search_grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .capabilities(CapabilitySet::single(Capability::Read))
            .build()
            .unwrap();
        grants.insert(no_search_digest, "read-only-no-search", no_search_grant);

        let hub = Hub::builder(
            InstanceId::new("inst-hub").unwrap(),
            ReadPorts {
                search: Arc::new(FakeSearch { degraded }),
                reader: Arc::new(FakeReader),
                recall: Arc::new(FakeRecall),
            },
            Arc::new(NoopAudit),
        )
        .build();
        let auth = Arc::new(BearerTokens::new(Arc::clone(&grants) as Arc<dyn GrantStore>));
        let app = router(hub, auth, security);

        Self {
            app,
            grants,
            full_token,
            full_digest,
            work_only_token,
            no_search_token,
        }
    }

    async fn post_mcp(
        &self,
        host: Option<&str>,
        origin: Option<&str>,
        auth_header: Option<&str>,
        protocol_version: Option<&str>,
        body: String,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let mut builder = Request::builder().method("POST").uri("/mcp");
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        if let Some(h) = host {
            builder = builder.header(header::HOST, h);
        }
        if let Some(o) = origin {
            builder = builder.header(header::ORIGIN, o);
        }
        if let Some(a) = auth_header {
            builder = builder.header(header::AUTHORIZATION, a);
        }
        if let Some(v) = protocol_version {
            builder = builder.header(MCP_PROTOCOL_VERSION_HEADER, v);
        }

        let req = builder.body(Body::from(body)).unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        (status, headers, text)
    }

    async fn call_json(
        &self,
        token: &str,
        protocol_version: Option<&str>,
        payload: Value,
    ) -> (StatusCode, Value) {
        let auth = format!("Bearer {token}");
        let (status, _, text) = self
            .post_mcp(
                Some("127.0.0.1:7420"),
                None,
                Some(&auth),
                protocol_version,
                payload.to_string(),
            )
            .await;
        let json: Value = serde_json::from_str(&text).unwrap();
        (status, json)
    }
}

#[tokio::test]
async fn initializes_across_supported_versions_and_accepts_initialized_notification() {
    let h = TestHarness::new(false, OriginHostPolicy::loopback());

    for ver in ["2024-11-05", "2025-03-26", "2025-06-18"] {
        let (status, resp) = h
            .call_json(
                &h.full_token,
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": ver }
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(resp["result"]["protocolVersion"], ver);
        assert_eq!(resp["result"]["serverInfo"]["name"], "lattice-hub");
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }

    let (_, fallback) = h
        .call_json(
            &h.full_token,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": { "protocolVersion": "2099-01-01" }
            }),
        )
        .await;
    assert_eq!(fallback["result"]["protocolVersion"], "2025-06-18");

    let auth = format!("Bearer {}", h.full_token);
    let (status, _, body) = h
        .post_mcp(
            Some("localhost:7420"),
            None,
            Some(&auth),
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(body.is_empty());
}

#[tokio::test]
async fn tools_list_exposes_read_only_schemas_and_annotations() {
    let h = TestHarness::new(false, OriginHostPolicy::loopback());
    let (status, resp) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let tools = resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["search", "read", "recall"]);
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        assert_eq!(tool["annotations"]["idempotentHint"], true);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    assert!(tools[1]["inputSchema"]["properties"]["passageId"].is_object());
    assert!(tools[1]["inputSchema"]["properties"]["documentId"].is_object());
}

#[tokio::test]
async fn search_dual_version_rendering_degradation_and_policy_errors() {
    let h = TestHarness::new(false, OriginHostPolicy::loopback());

    let (status, v_new) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "search", "arguments": { "query": "memory" } }
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v_new["result"]["isError"], false);
    assert!(v_new["result"]["structuredContent"]["items"].is_array());
    assert!(v_new["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Notes on Memory"));

    let (_, v_old) = h
        .call_json(
            &h.full_token,
            Some("2024-11-05"),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "search", "arguments": { "query": "memory" } }
            }),
        )
        .await;
    assert_eq!(v_old["result"]["isError"], false);
    assert!(v_old["result"].get("structuredContent").is_none());

    // Absent MCP-Protocol-Version header defaults to 2025-03-26 (no structuredContent).
    let (_, v_absent) = h
        .call_json(
            &h.full_token,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": { "name": "search", "arguments": { "query": "memory" } }
            }),
        )
        .await;
    assert_eq!(v_absent["result"]["isError"], false);
    assert!(v_absent["result"].get("structuredContent").is_none());

    let (_, forbidden_vault) = h
        .call_json(
            &h.work_only_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "search",
                    "arguments": { "query": "secret", "vaults": ["finance"] }
                }
            }),
        )
        .await;
    assert_eq!(forbidden_vault["result"]["isError"], true);
    assert_eq!(
        forbidden_vault["result"]["structuredContent"]["code"],
        "forbidden_vault"
    );

    let (_, forbidden_cap) = h
        .call_json(
            &h.no_search_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "search", "arguments": { "query": "anything" } }
            }),
        )
        .await;
    assert_eq!(forbidden_cap["result"]["isError"], true);
    assert_eq!(
        forbidden_cap["result"]["structuredContent"]["code"],
        "forbidden_capability"
    );

    let degraded = TestHarness::new(true, OriginHostPolicy::loopback());
    let (_, deg_resp) = degraded
        .call_json(
            &degraded.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "search", "arguments": { "query": "memory" } }
            }),
        )
        .await;
    assert_eq!(deg_resp["result"]["isError"], false);
    assert_eq!(
        deg_resp["result"]["structuredContent"]["degraded"],
        "embeddings_unavailable"
    );
    assert!(deg_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("embeddings_unavailable"));
}

#[tokio::test]
async fn read_and_recall_success_and_domain_errors() {
    let h = TestHarness::new(false, OriginHostPolicy::loopback());

    let (_, read_ok) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "read", "arguments": { "passageId": "passage-1" } }
            }),
        )
        .await;
    assert_eq!(read_ok["result"]["isError"], false);
    assert_eq!(
        read_ok["result"]["structuredContent"]["items"][0]["text"],
        "Full passage body."
    );

    let (_, read_missing) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "read", "arguments": { "passageId": "out-of-scope-id" } }
            }),
        )
        .await;
    assert_eq!(read_missing["result"]["isError"], true);
    assert_eq!(
        read_missing["result"]["structuredContent"]["code"],
        "not_found"
    );

    let (_, recall_ok) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "recall", "arguments": {} }
            }),
        )
        .await;
    assert_eq!(recall_ok["result"]["isError"], false);
    assert_eq!(
        recall_ok["result"]["structuredContent"]["nextCursor"],
        "page-2"
    );

    let (_, recall_bad_cursor) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "recall", "arguments": { "cursor": "bad-cursor" } }
            }),
        )
        .await;
    assert_eq!(recall_bad_cursor["result"]["isError"], true);
    assert_eq!(
        recall_bad_cursor["result"]["structuredContent"]["code"],
        "invalid_cursor"
    );
}

#[tokio::test]
async fn auth_failures_are_identical_and_revocation_is_immediate() {
    let h = TestHarness::new(false, OriginHostPolicy::loopback());
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    let (ok_status, _, _) = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            Some(&format!("Bearer {}", h.full_token)),
            None,
            ping.clone(),
        )
        .await;
    assert_eq!(ok_status, StatusCode::OK);

    // Revoke the previously valid token; must fail on the very next request.
    h.grants.revoke(&h.full_digest);

    let missing = h
        .post_mcp(Some("127.0.0.1:7420"), None, None, None, ping.clone())
        .await;
    let malformed = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            Some("Basic dXNlcjpwYXNz"),
            None,
            ping.clone(),
        )
        .await;
    let unknown = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            Some("Bearer 0000000000000000000000000000000000000000000000000000000000000000"),
            None,
            ping.clone(),
        )
        .await;
    let revoked = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            Some(&format!("Bearer {}", h.full_token)),
            None,
            ping,
        )
        .await;

    for (status, headers, body) in [&missing, &malformed, &unknown, &revoked] {
        assert_eq!(*status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            headers
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some("Bearer")
        );
        assert_eq!(body, &missing.2);
    }
}

#[tokio::test]
async fn host_and_origin_guard_and_jsonrpc_protocol_errors() {
    let policy = OriginHostPolicy::loopback()
        .with_host("hub.example.com")
        .unwrap()
        .with_origin("https://app.example.com")
        .unwrap();
    let h = TestHarness::new(false, policy);
    let auth = format!("Bearer {}", h.full_token);
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    let (bad_host, _, _) = h
        .post_mcp(Some("evil.example"), None, Some(&auth), None, ping.clone())
        .await;
    assert_eq!(bad_host, StatusCode::FORBIDDEN);

    let (missing_host, _, _) = h
        .post_mcp(None, None, Some(&auth), None, ping.clone())
        .await;
    assert_eq!(missing_host, StatusCode::FORBIDDEN);

    let (bad_origin, _, _) = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            Some("https://evil.example"),
            Some(&auth),
            None,
            ping.clone(),
        )
        .await;
    assert_eq!(bad_origin, StatusCode::FORBIDDEN);

    let (ok_origin, _, _) = h
        .post_mcp(
            Some("hub.example.com"),
            Some("https://app.example.com"),
            Some(&auth),
            None,
            ping,
        )
        .await;
    assert_eq!(ok_origin, StatusCode::OK);

    let (parse_status, _, parse_body) = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            Some(&auth),
            None,
            "{not-json".to_owned(),
        )
        .await;
    assert_eq!(parse_status, StatusCode::OK);
    let parse_json: Value = serde_json::from_str(&parse_body).unwrap();
    assert_eq!(parse_json["error"]["code"], -32700);

    let (_, unknown_method) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({ "jsonrpc": "2.0", "id": 9, "method": "no/such/method" }),
        )
        .await;
    assert_eq!(unknown_method["error"]["code"], -32601);

    let (_, bad_id) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({ "jsonrpc": "2.0", "id": true, "method": "ping" }),
        )
        .await;
    assert_eq!(bad_id["id"], Value::Null);
    assert_eq!(bad_id["error"]["code"], -32600);

    // Explicit `"id": null` is a JSON-RPC request (NOT a notification) and MUST receive a response.
    let (null_id_status, null_id_resp) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
        )
        .await;
    assert_eq!(null_id_status, StatusCode::OK);
    assert_eq!(null_id_resp["id"], Value::Null);
    assert_eq!(null_id_resp["result"], json!({}));

    // Unauthenticated POST /mcp rejects with 401 BEFORE DefaultBodyLimit runs (> 1 MiB body).
    let (unauth_big_status, unauth_big_headers, _) = h
        .post_mcp(
            Some("127.0.0.1:7420"),
            None,
            None,
            None,
            " ".repeat(lattice_mcp::MAX_JSONRPC_BODY_BYTES + 1024),
        )
        .await;
    assert_eq!(unauth_big_status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth_big_headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok()),
        Some("Bearer")
    );

    let (_, blank_doc) = h
        .call_json(
            &h.full_token,
            Some("2025-06-18"),
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "read", "arguments": { "documentId": "   " } }
            }),
        )
        .await;
    assert_eq!(blank_doc["error"]["code"], -32602);

    let health_req = Request::builder()
        .method("GET")
        .uri("/health")
        .header(header::HOST, "127.0.0.1:7420")
        .body(Body::empty())
        .unwrap();
    let health_resp = h.app.clone().oneshot(health_req).await.unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn cors_preflight_and_allowlisted_origin_headers() {
    let policy = OriginHostPolicy::loopback()
        .with_host("hub.example.com")
        .unwrap()
        .with_origin("https://app.example.com")
        .unwrap();
    let h = TestHarness::new(false, policy);
    let auth = format!("Bearer {}", h.full_token);
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    // 1. Allowlisted OPTIONS preflight succeeds with 204 No Content without Authorization.
    let preflight_req = Request::builder()
        .method("OPTIONS")
        .uri("/mcp")
        .header(header::HOST, "hub.example.com")
        .header(header::ORIGIN, "https://app.example.com")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(
            header::ACCESS_CONTROL_REQUEST_HEADERS,
            "Authorization, Content-Type",
        )
        .body(Body::empty())
        .unwrap();
    let preflight_resp = h.app.clone().oneshot(preflight_req).await.unwrap();
    assert_eq!(preflight_resp.status(), StatusCode::NO_CONTENT);
    let pf_headers = preflight_resp.headers();
    assert_eq!(
        pf_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    assert_eq!(
        pf_headers
            .get(header::ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|v| v.to_str().ok()),
        Some("GET, POST, PUT, DELETE, OPTIONS")
    );
    let allow_headers = pf_headers
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    for required in [
        "Authorization",
        "Content-Type",
        "Accept",
        "Mcp-Session-Id",
        "Last-Event-ID",
    ] {
        assert!(
            allow_headers.contains(required),
            "Access-Control-Allow-Headers `{allow_headers}` missing `{required}`"
        );
    }
    assert_eq!(
        pf_headers
            .get(header::ACCESS_CONTROL_MAX_AGE)
            .and_then(|v| v.to_str().ok()),
        Some("600")
    );
    assert_eq!(
        pf_headers.get(header::VARY).and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    let pf_body = preflight_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert!(pf_body.is_empty());

    // 2. Disallowed OPTIONS preflight is rejected with 403 Forbidden and no ACAO header.
    let bad_preflight_req = Request::builder()
        .method("OPTIONS")
        .uri("/mcp")
        .header(header::HOST, "hub.example.com")
        .header(header::ORIGIN, "https://evil.example.com")
        .body(Body::empty())
        .unwrap();
    let bad_preflight_resp = h.app.clone().oneshot(bad_preflight_req).await.unwrap();
    assert_eq!(bad_preflight_resp.status(), StatusCode::FORBIDDEN);
    assert!(bad_preflight_resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    // 3. Allowlisted POST returns Access-Control-Allow-Origin (exact origin, never *) + Vary: Origin.
    let (post_status, post_headers, _) = h
        .post_mcp(
            Some("hub.example.com"),
            Some("https://app.example.com"),
            Some(&auth),
            None,
            ping.clone(),
        )
        .await;
    assert_eq!(post_status, StatusCode::OK);
    assert_eq!(
        post_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    assert_eq!(
        post_headers.get(header::VARY).and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    // 4. Unauthenticated POST from an allowlisted origin still carries ACAO + Vary: Origin on 401.
    let (unauth_status, unauth_headers, _) = h
        .post_mcp(
            Some("hub.example.com"),
            Some("https://app.example.com"),
            None,
            None,
            ping.clone(),
        )
        .await;
    assert_eq!(unauth_status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauth_headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://app.example.com")
    );
    assert_eq!(
        unauth_headers
            .get(header::VARY)
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    // 5. Request without Origin header emits no Access-Control-Allow-Origin header.
    let (no_origin_status, no_origin_headers, _) = h
        .post_mcp(Some("127.0.0.1:7420"), None, Some(&auth), None, ping)
        .await;
    assert_eq!(no_origin_status, StatusCode::OK);
    assert!(no_origin_headers
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}
