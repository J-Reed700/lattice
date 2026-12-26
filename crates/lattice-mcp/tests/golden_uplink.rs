//! Golden HTTP & MCP tests for P2 staged blob routes (`HEAD|PUT /v1/blobs/{sha256}`)
//! and the `import` MCP tool.

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]
#![allow(clippy::string_slice)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use lattice_hub::domain::{
    AuditEntry, BlobPresence, ClientId, ContentDigest, Cursor, DocumentRef, Grant,
    GrantableSensitivity, HubError, HubResult, ImportReceipt, ImportRequest, InstanceId, ListPage,
    MemoryFact, MemoryId, Passage, PassageQuery, RecallQuery, SearchPage, SourceRef, SourceText,
    StagedBlob, TokenDigest, VaultId, VaultSelector,
};
use lattice_hub::policy::{EffectiveScope, WriteScope};
use lattice_hub::ports::{
    AuditLog, BlobStaging, BlobStream, GrantStore, Ingestor, MemoryRecall, PassageSearch,
    SourceReader,
};
use lattice_hub::{Hub, ReadPorts, UplinkPorts};
use lattice_mcp::{
    generate_bearer_token, router, BearerTokens, OriginHostPolicy, MAX_JSONRPC_BODY_BYTES,
    MCP_PROTOCOL_VERSION_HEADER,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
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

struct EmptyRecall;
#[async_trait]
impl MemoryRecall for EmptyRecall {
    async fn recall(
        &self,
        _q: &RecallQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        Ok(ListPage::new(Vec::new(), None))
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
struct NoopAudit;
#[async_trait]
impl AuditLog for NoopAudit {
    async fn record(&self, _entry: AuditEntry) {}
}

#[derive(Default)]
struct FakeStaging {
    blobs: Mutex<HashMap<ContentDigest, u64>>,
    max_blob_bytes: Option<u64>,
    quota_bytes: Option<u64>,
}

#[async_trait]
impl BlobStaging for FakeStaging {
    async fn exists_for_scope(
        &self,
        sha256: &ContentDigest,
        _client: &ClientId,
        _scope: &WriteScope,
    ) -> HubResult<BlobPresence> {
        let guard = self.blobs.lock().unwrap();
        match guard.get(sha256) {
            Some(&size_bytes) => Ok(BlobPresence::Present { size_bytes }),
            None => Ok(BlobPresence::Missing),
        }
    }

    async fn stage(
        &self,
        sha256: &ContentDigest,
        _client: &ClientId,
        mut stream: BlobStream,
    ) -> HubResult<StagedBlob> {
        let mut hasher = Sha256::new();
        let mut total: u64 = 0;
        let mut buf = [0u8; 16 * 1024];

        loop {
            let n = stream
                .read(&mut buf)
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if let Some(max_bytes) = self.max_blob_bytes {
                if total > max_bytes {
                    return Err(HubError::PayloadTooLarge { max_bytes });
                }
            }
            hasher.update(&buf[..n]);
        }

        let actual: [u8; 32] = hasher.finalize().into();
        if actual != *sha256.as_bytes() {
            return Err(HubError::DigestMismatch);
        }

        let mut guard = self.blobs.lock().unwrap();
        if let Some(&existing_size) = guard.get(sha256) {
            return Ok(StagedBlob {
                sha256: *sha256,
                size_bytes: existing_size,
                already_staged: true,
            });
        }

        if let Some(quota) = self.quota_bytes {
            let used: u64 = guard.values().copied().sum();
            if used.saturating_add(total) > quota {
                return Err(HubError::QuotaExceeded);
            }
        }

        guard.insert(*sha256, total);
        Ok(StagedBlob {
            sha256: *sha256,
            size_bytes: total,
            already_staged: false,
        })
    }
}

#[derive(Default)]
struct FakeIngestor {
    staged: Arc<FakeStaging>,
    imported: Mutex<HashSet<ContentDigest>>,
}

#[async_trait]
impl Ingestor for FakeIngestor {
    async fn import(
        &self,
        _client: &ClientId,
        _scope: &WriteScope,
        req: ImportRequest,
    ) -> HubResult<ImportReceipt> {
        let present = self.staged.blobs.lock().unwrap().contains_key(&req.blob);
        if !present {
            return Err(HubError::BlobNotFound);
        }

        let mut imported = self.imported.lock().unwrap();
        let already_existed = !imported.insert(req.blob);
        Ok(ImportReceipt {
            document: DocumentRef {
                id: format!("doc-{}", &req.blob.to_hex()[..8]),
                title: req
                    .meta
                    .title
                    .unwrap_or_else(|| req.meta.filename.as_str().to_owned()),
                path_or_url: req.meta.source_url,
            },
            vault: req.meta.target_vault,
            already_existed,
            indexing_queued: !already_existed,
        })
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
}

#[async_trait]
impl GrantStore for InMemoryGrants {
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>> {
        Ok(self.entries.lock().unwrap().get(digest).cloned())
    }
}

struct UplinkHarness {
    app: axum::Router,
    spoke_token: String,
    work_only_spoke_token: String,
    read_only_token: String,
}

impl UplinkHarness {
    fn new(staging: Option<Arc<FakeStaging>>, _ingestor: bool) -> Self {
        let grants = Arc::new(InMemoryGrants::default());
        let (spoke_token, spoke_digest) = generate_bearer_token();
        let (work_only_spoke_token, work_digest) = generate_bearer_token();
        let (read_only_token, ro_digest) = generate_bearer_token();

        grants.insert(
            spoke_digest,
            "spoke-mac",
            Grant::spoke_write_only(VaultSelector::all()),
        );
        grants.insert(
            work_digest,
            "spoke-work",
            Grant::spoke_write_only(VaultSelector::only([VaultId::new("work").unwrap()])),
        );
        grants.insert(
            ro_digest,
            "reader",
            Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
        );

        let mut builder = Hub::builder(
            InstanceId::new("inst-hub").unwrap(),
            ReadPorts {
                search: Arc::new(EmptySearch),
                reader: Arc::new(EmptyReader),
                recall: Arc::new(EmptyRecall),
            },
            Arc::new(NoopAudit),
        );
        if let Some(ref st) = staging {
            builder = builder.with_uplink(UplinkPorts {
                staging: Arc::clone(st) as Arc<dyn BlobStaging>,
                ingestor: Arc::new(FakeIngestor {
                    staged: Arc::clone(st),
                    imported: Mutex::new(HashSet::new()),
                }),
            });
        }
        let hub = builder.build();

        let auth = Arc::new(BearerTokens::new(grants as Arc<dyn GrantStore>));
        let app = router(hub, auth, OriginHostPolicy::loopback());

        Self {
            app,
            spoke_token,
            work_only_spoke_token,
            read_only_token,
        }
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        (status, headers, bytes)
    }

    async fn call_mcp(
        &self,
        token: &str,
        protocol_version: &str,
        payload: Value,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:7420")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(MCP_PROTOCOL_VERSION_HEADER, protocol_version)
            .body(Body::from(payload.to_string()))
            .unwrap();
        let (status, _, bytes) = self.send(req).await;
        (status, serde_json::from_slice(&bytes).unwrap())
    }
}

fn digest_of(bytes: &[u8]) -> ContentDigest {
    let raw: [u8; 32] = Sha256::digest(bytes).into();
    ContentDigest::from_bytes(raw)
}

#[tokio::test]
async fn head_and_put_blobs_streaming_idempotency_and_errors() {
    let staging = Arc::new(FakeStaging::default());
    let h = UplinkHarness::new(Some(staging), true);

    // Payload > 1 MiB proves /v1/blobs/{sha256} is NOT blocked by /mcp's 1 MiB body limit.
    let large_payload = vec![0xABu8; MAX_JSONRPC_BODY_BYTES + 512 * 1024];
    let digest = digest_of(&large_payload);
    let uri = format!("/v1/blobs/{digest}");

    // 1. HEAD before upload -> 404
    let (status, _, _) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 2. PUT valid > 1 MiB payload -> 201 Created
    let (status, _, body) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::from(large_payload.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["sha256"], digest.to_hex());
    assert_eq!(json["sizeBytes"], large_payload.len());
    assert_eq!(json["alreadyStaged"], false);

    // 3. PUT again -> 200 OK (alreadyStaged: true)
    let (status, _, body) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::from(large_payload.clone()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["alreadyStaged"], true);

    // 4. HEAD after upload -> 200 OK with Content-Length and empty body
    let (status, headers, body) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some(large_payload.len().to_string().as_str())
    );
    assert!(body.is_empty());

    // 5. Digest mismatch -> 400 Bad Request
    let wrong_digest = digest_of(b"different");
    let (status, _, body) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(format!("/v1/blobs/{wrong_digest}"))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::from("actual"))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "digest_mismatch");

    // 6. Invalid digest format -> 400 Bad Request
    let (status, _, _) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri("/v1/blobs/NOT-HEX")
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 7. Missing auth -> 401 with WWW-Authenticate: Bearer
    let (status, headers, _) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok()),
        Some("Bearer")
    );

    // 8. Missing Import capability -> 403 Forbidden
    let (status, _, _) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", h.read_only_token),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(&uri)
                .header(header::HOST, "127.0.0.1:7420")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", h.read_only_token),
                )
                .body(Body::from("x"))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 9. Bad Origin/Host -> 403 Forbidden
    let (status, _, _) = h
        .send(
            Request::builder()
                .method("HEAD")
                .uri(&uri)
                .header(header::HOST, "evil.example")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 10. Oversized JSON-RPC POST to /mcp is STILL rejected with 413
    let (status, _, _) = h
        .send(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(vec![b' '; MAX_JSONRPC_BODY_BYTES + 1]))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn put_blob_enforces_payload_limit_quota_and_feature_disabled() {
    let limited = Arc::new(FakeStaging {
        max_blob_bytes: Some(8),
        ..FakeStaging::default()
    });
    let h = UplinkHarness::new(Some(limited), false);
    let too_big = b"0123456789";
    let (status, _, body) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(format!("/v1/blobs/{}", digest_of(too_big)))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::from(&too_big[..]))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "payload_too_large");
    assert_eq!(json["maxBytes"], 8);

    let quota_staging = Arc::new(FakeStaging {
        quota_bytes: Some(4),
        ..FakeStaging::default()
    });
    let hq = UplinkHarness::new(Some(quota_staging), false);
    let over_quota = b"12345";
    let (status, _, body) = hq
        .send(
            Request::builder()
                .method("PUT")
                .uri(format!("/v1/blobs/{}", digest_of(over_quota)))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", hq.spoke_token))
                .body(Body::from(&over_quota[..]))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "quota_exceeded");

    // Read-only hub without BlobStaging returns 501 Not Implemented
    let ro = UplinkHarness::new(None, false);
    let sample = b"hi";
    let (status, _, _) = ro
        .send(
            Request::builder()
                .method("HEAD")
                .uri(format!("/v1/blobs/{}", digest_of(sample)))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", ro.spoke_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);

    let (status, _, body) = ro
        .send(
            Request::builder()
                .method("PUT")
                .uri(format!("/v1/blobs/{}", digest_of(sample)))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", ro.spoke_token))
                .body(Body::from(&sample[..]))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "feature_disabled");
}

#[tokio::test]
async fn tools_list_gates_import_and_import_tool_handles_versions_and_errors() {
    // Read-only hub omits `import` from tools/list; write-only spoke sees zero
    // tools while a read-only caller sees search/read/recall.
    let ro = UplinkHarness::new(None, false);
    let (_, list_ro_spoke) = ro
        .call_mcp(
            &ro.spoke_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .await;
    let names_ro_spoke: Vec<&str> = list_ro_spoke["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names_ro_spoke.is_empty());

    let (_, list_ro_reader) = ro
        .call_mcp(
            &ro.read_only_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" }),
        )
        .await;
    let names_ro_reader: Vec<&str> = list_ro_reader["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names_ro_reader, vec!["search", "read", "recall"]);

    let sample = b"hello lattice";
    let digest = digest_of(sample);
    let (_, disabled) = ro
        .call_mcp(
            &ro.spoke_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": { "sha256": digest.to_hex(), "filename": "note.md" }
                }
            }),
        )
        .await;
    assert_eq!(disabled["result"]["isError"], true);
    assert_eq!(
        disabled["result"]["structuredContent"]["code"],
        "feature_disabled"
    );

    // Hub with BlobStaging + Ingestor exposes ONLY `import` to a write-only spoke
    // (never `search`/`read`/`recall`), while a read-only client never sees `import`.
    let staging = Arc::new(FakeStaging::default());
    let h = UplinkHarness::new(Some(staging), true);
    let (_, list_rw) = h
        .call_mcp(
            &h.spoke_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        )
        .await;
    let tools = list_rw["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    let import_tool = &tools[0];
    assert_eq!(import_tool["name"], "import");
    assert_eq!(import_tool["annotations"]["readOnlyHint"], false);
    assert_eq!(import_tool["annotations"]["destructiveHint"], false);
    assert_eq!(import_tool["annotations"]["idempotentHint"], true);
    assert_eq!(import_tool["annotations"]["openWorldHint"], false);
    assert!(import_tool["inputSchema"]["properties"]["sha256"].is_object());
    assert!(import_tool["inputSchema"]["properties"]["filename"].is_object());
    assert!(import_tool["inputSchema"]["properties"]["mimeType"].is_object());
    assert!(import_tool["inputSchema"]["properties"]["sourceUrl"].is_object());
    assert!(import_tool["inputSchema"]["properties"]
        .get("originInstance")
        .is_none());

    let (_, list_rw_reader) = h
        .call_mcp(
            &h.read_only_token,
            "2025-06-18",
            json!({ "jsonrpc": "2.0", "id": 30, "method": "tools/list" }),
        )
        .await;
    let reader_names: Vec<&str> = list_rw_reader["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(reader_names, vec!["search", "read", "recall"]);

    // Calling import before staging -> blob_not_found
    let (_, missing) = h
        .call_mcp(
            &h.spoke_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": { "sha256": digest.to_hex(), "filename": "note.md" }
                }
            }),
        )
        .await;
    assert_eq!(missing["result"]["isError"], true);
    assert_eq!(
        missing["result"]["structuredContent"]["code"],
        "blob_not_found"
    );

    // Stage the blob via PUT /v1/blobs/{sha256}
    let (put_status, _, _) = h
        .send(
            Request::builder()
                .method("PUT")
                .uri(format!("/v1/blobs/{digest}"))
                .header(header::HOST, "127.0.0.1:7420")
                .header(header::AUTHORIZATION, format!("Bearer {}", h.spoke_token))
                .body(Body::from(&sample[..]))
                .unwrap(),
        )
        .await;
    assert_eq!(put_status, StatusCode::CREATED);

    // Import on 2025-06-18 includes structuredContent
    let (_, ok_new) = h
        .call_mcp(
            &h.spoke_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": {
                        "sha256": digest.to_hex(),
                        "filename": "note.md",
                        "vault": "work",
                        "title": "My Note",
                        "mimeType": "text/markdown"
                    }
                }
            }),
        )
        .await;
    assert_eq!(ok_new["result"]["isError"], false);
    assert_eq!(
        ok_new["result"]["structuredContent"]["alreadyExisted"],
        false
    );
    assert_eq!(
        ok_new["result"]["structuredContent"]["indexingQueued"],
        true
    );
    assert_eq!(ok_new["result"]["structuredContent"]["vault"], "work");
    assert!(ok_new["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("My Note"));

    // Idempotent re-import on 2024-11-05 omits structuredContent
    let (_, ok_old) = h
        .call_mcp(
            &h.spoke_token,
            "2024-11-05",
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": {
                        "sha256": digest.to_hex(),
                        "filename": "note.md",
                        "vault": "work",
                        "title": "My Note"
                    }
                }
            }),
        )
        .await;
    assert_eq!(ok_old["result"]["isError"], false);
    assert!(ok_old["result"].get("structuredContent").is_none());
    assert!(ok_old["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Already imported"));

    // Forbidden vault -> isError: true, code: forbidden_vault
    let (_, fv) = h
        .call_mcp(
            &h.work_only_spoke_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": {
                        "sha256": digest.to_hex(),
                        "filename": "note.md",
                        "vault": "finance"
                    }
                }
            }),
        )
        .await;
    assert_eq!(fv["result"]["isError"], true);
    assert_eq!(fv["result"]["structuredContent"]["code"], "forbidden_vault");

    // Missing Import capability -> isError: true, code: forbidden_capability
    let (_, fc) = h
        .call_mcp(
            &h.read_only_token,
            "2025-06-18",
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "import",
                    "arguments": { "sha256": digest.to_hex(), "filename": "note.md" }
                }
            }),
        )
        .await;
    assert_eq!(fc["result"]["isError"], true);
    assert_eq!(
        fc["result"]["structuredContent"]["code"],
        "forbidden_capability"
    );

    // Path traversal, drive-prefix, ADS, and Windows reserved filenames -> JSON-RPC -32602
    for (idx, unsafe_name) in ["../escape.pdf", "C:evil.dll", "file:ads", "CON.txt"]
        .iter()
        .enumerate()
    {
        let (_, bad_name) = h
            .call_mcp(
                &h.spoke_token,
                "2025-06-18",
                json!({
                    "jsonrpc": "2.0",
                    "id": 9 + idx,
                    "method": "tools/call",
                    "params": {
                        "name": "import",
                        "arguments": { "sha256": digest.to_hex(), "filename": unsafe_name }
                    }
                }),
            )
            .await;
        assert_eq!(
            bad_name["error"]["code"], -32602,
            "expected -32602 for unsafe filename {unsafe_name:?}"
        );
    }
}
