//! Golden HTTP tests for pull-sync endpoints (`GET /v1/blobs/{sha256}`,
//! `GET /v1/sync/documents`, and `GET /v1/sync/memories`).

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

use std::collections::HashMap;
use std::io::Cursor as IoCursor;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use lattice_hub::domain::{
    AuditEntry, Capability, CapabilitySet, ClientId, ContentDigest, Cursor, FactKind, FactScope,
    Grant, GrantableSensitivity, HubError, HubResult, ImportFilename, InstanceId, ListPage,
    ManifestEntry, ManifestQuery, MemoryFact, MemoryId, MemorySyncEntry, MemorySyncPage,
    MemorySyncQuery, MemorySyncScopeSummary, MemorySyncStatus, OperationId, Passage, PassageQuery,
    Provenance, RecallQuery, SearchPage, SourceRef, SourceText, TokenDigest, Trust, Validity,
    VaultId, VaultSelector, VaultSummary, MAX_MANIFEST_LIMIT, MAX_MEMORY_SYNC_LIMIT,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{
    AuditLog, BlobDownload, BlobReader, DocumentManifest, GrantStore, MemoryRecall, MemorySyncFeed,
    PassageSearch, SourceReader,
};
use lattice_hub::{Hub, ReadPorts, SyncPorts};
use lattice_mcp::{
    generate_bearer_token, router, BearerTokens, OriginHostPolicy, MAX_JSONRPC_BODY_BYTES,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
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

struct FakeManifest {
    entries: Vec<ManifestEntry>,
}

#[async_trait]
impl DocumentManifest for FakeManifest {
    async fn list_documents(
        &self,
        query: &ManifestQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<ManifestEntry>> {
        let filtered: Vec<ManifestEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.vaults.iter().any(|v| scope.vaults().contains(&v.id)))
            .cloned()
            .collect();

        let start = match query.cursor.as_ref().map(Cursor::as_str) {
            None => 0,
            Some("after-1") => 1,
            Some(_) => return Err(HubError::InvalidCursor),
        };

        let remaining = filtered.get(start..).unwrap_or(&[]);
        let page_end = remaining.len().min(query.limit);
        let items = remaining.get(..page_end).unwrap_or(&[]).to_vec();
        let next = if start + page_end < filtered.len() {
            Some(Cursor::new("after-1").unwrap())
        } else {
            None
        };
        Ok(ListPage::new(items, next).with_watermark(Some(Cursor::new("wm-docs-1").unwrap())))
    }
}

struct FakeMemorySyncFeed {
    entries: Vec<MemorySyncEntry>,
    seen_callers: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl MemorySyncFeed for FakeMemorySyncFeed {
    async fn list_memory_sync(
        &self,
        query: &MemorySyncQuery,
        scope: &EffectiveScope,
        caller: &ClientId,
    ) -> HubResult<MemorySyncPage> {
        self.seen_callers
            .lock()
            .unwrap()
            .push(caller.as_str().to_owned());

        let filtered: Vec<MemorySyncEntry> = self
            .entries
            .iter()
            .filter(|entry| match &entry.scope {
                FactScope::Personal => scope.include_personal_memory(),
                FactScope::Space(v) => scope.vaults().contains(v),
            })
            .cloned()
            .collect();

        let start = match query.cursor.as_ref().map(Cursor::as_str) {
            None => 0,
            Some("mem-after-1") => 1,
            Some("mem-after-2") => 2,
            Some(_) => return Err(HubError::InvalidCursor),
        };

        let remaining = filtered.get(start..).unwrap_or(&[]);
        let page_end = remaining.len().min(query.limit);
        let items = remaining.get(..page_end).unwrap_or(&[]).to_vec();
        let next_cursor = if start + page_end < filtered.len() {
            let token = if start + page_end == 1 {
                "mem-after-1"
            } else {
                "mem-after-2"
            };
            Some(Cursor::new(token).unwrap())
        } else {
            None
        };
        let accessible_vaults = match scope.vaults() {
            VaultSelector::All => vec![VaultId::new("work").unwrap()],
            VaultSelector::Only(set) => set.iter().cloned().collect(),
        };
        Ok(MemorySyncPage {
            items,
            next_cursor,
            watermark: Some(Cursor::new("wm-mem-1").unwrap()),
            omitted: 0,
            scope_summary: MemorySyncScopeSummary {
                include_personal_memory: scope.include_personal_memory(),
                accessible_vaults,
            },
        })
    }
}

struct FakeBlobReader {
    blobs: HashMap<ContentDigest, (Vec<u8>, Option<String>)>,
}

#[async_trait]
impl BlobReader for FakeBlobReader {
    async fn open_blob(
        &self,
        sha256: &ContentDigest,
        _scope: &EffectiveScope,
    ) -> HubResult<BlobDownload> {
        let Some((bytes, mime_type)) = self.blobs.get(sha256) else {
            return Err(HubError::NotFound);
        };
        Ok(BlobDownload {
            sha256: *sha256,
            size_bytes: bytes.len() as u64,
            mime_type: mime_type.clone(),
            stream: Box::new(IoCursor::new(bytes.clone())),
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

fn digest_of(bytes: &[u8]) -> ContentDigest {
    let raw: [u8; 32] = Sha256::digest(bytes).into();
    ContentDigest::from_bytes(raw)
}

fn sample_entry(doc_id: &str, vault_id: &str, sha256: ContentDigest) -> ManifestEntry {
    let ts = chrono::DateTime::from_timestamp(1_766_000_000, 0).unwrap();
    ManifestEntry {
        document_id: doc_id.to_owned(),
        sha256,
        filename: ImportFilename::new(format!("{doc_id}.pdf")).unwrap(),
        title: format!("Title {doc_id}"),
        mime_type: Some("application/pdf".to_owned()),
        source_url: Some("https://example.com/doc.pdf".to_owned()),
        size_bytes: 1234,
        vaults: vec![VaultSummary {
            id: VaultId::new(vault_id).unwrap(),
            name: vault_id.to_owned(),
            sensitivity: GrantableSensitivity::PERSONAL,
        }],
        provenance: Provenance {
            instance: InstanceId::new("inst-hub").unwrap(),
            client: Some(ClientId::new("spoke-mac").unwrap()),
            trust: Trust::Owner,
            observed_at: ts,
        },
        created_at: ts,
        updated_at: ts,
    }
}

fn sample_memory(
    id: &str,
    scope: FactScope,
    status: MemorySyncStatus,
    origin_op: Option<&str>,
) -> MemorySyncEntry {
    let ts = chrono::DateTime::from_timestamp(1_766_000_000, 0).unwrap();
    MemorySyncEntry {
        id: MemoryId::new(id).unwrap(),
        statement: format!("Statement {id}"),
        kind: FactKind::Decision,
        scope,
        status,
        validity: Validity {
            valid_from: Some(ts),
            valid_until: None,
            verified_at: Some(ts),
        },
        origin_operation_id: origin_op.map(|op| OperationId::new(op).unwrap()),
        created_at: ts,
        updated_at: ts,
    }
}

struct PullSyncHarness {
    app: axum::Router,
    grants: Arc<InMemoryGrants>,
    seen_memory_callers: Arc<Mutex<Vec<String>>>,
    sync_token: String,
    sync_digest: TokenDigest,
    work_only_sync_token: String,
    read_only_no_sync_token: String,
    spoke_token: String,
    no_read_token: String,
    large_digest: ContentDigest,
    large_bytes: Vec<u8>,
    bad_mime_digest: ContentDigest,
    html_digest: ContentDigest,
    svg_digest: ContentDigest,
}

impl PullSyncHarness {
    fn new(wired: bool) -> Self {
        let grants = Arc::new(InMemoryGrants::default());
        let (sync_token, sync_digest) = generate_bearer_token();
        let (work_only_sync_token, work_digest) = generate_bearer_token();
        let (read_only_no_sync_token, ro_digest) = generate_bearer_token();
        let (spoke_token, spoke_digest) = generate_bearer_token();
        let (no_read_token, no_read_digest) = generate_bearer_token();

        grants.insert(
            sync_digest,
            "sync-client",
            Grant::spoke_sync(
                VaultSelector::all(),
                GrantableSensitivity::PERSONAL,
                VaultSelector::all(),
            ),
        );
        grants.insert(
            work_digest,
            "work-sync",
            Grant::spoke_sync(
                VaultSelector::only([VaultId::new("work").unwrap()]),
                GrantableSensitivity::PERSONAL,
                VaultSelector::only([VaultId::new("work").unwrap()]),
            ),
        );
        grants.insert(
            ro_digest,
            "plain-reader",
            Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
        );
        grants.insert(
            spoke_digest,
            "spoke-write-only",
            Grant::spoke_write_only(VaultSelector::all()),
        );
        let no_read_grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .capabilities(CapabilitySet::single(Capability::Search))
            .build()
            .unwrap();
        grants.insert(no_read_digest, "search-only", no_read_grant);

        let large_bytes: Vec<u8> = (0..(MAX_JSONRPC_BODY_BYTES + 256 * 1024))
            .map(|i| (i % 251) as u8)
            .collect();
        let large_digest = digest_of(&large_bytes);
        let bad_mime_bytes = b"raw-bytes".to_vec();
        let bad_mime_digest = digest_of(&bad_mime_bytes);
        let html_bytes = b"<html><script>alert(1)</script></html>".to_vec();
        let html_digest = digest_of(&html_bytes);
        let svg_bytes = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec();
        let svg_digest = digest_of(&svg_bytes);

        let seen_memory_callers = Arc::new(Mutex::new(Vec::new()));
        let mut builder = Hub::builder(
            InstanceId::new("inst-hub").unwrap(),
            ReadPorts {
                search: Arc::new(EmptySearch),
                reader: Arc::new(EmptyReader),
                recall: Arc::new(EmptyRecall),
            },
            Arc::new(NoopAudit),
        );

        if wired {
            let mut blobs = HashMap::new();
            blobs.insert(
                large_digest,
                (large_bytes.clone(), Some("application/pdf".to_owned())),
            );
            blobs.insert(
                bad_mime_digest,
                (bad_mime_bytes, Some("text/plain\r\nX-Evil: 1".to_owned())),
            );
            blobs.insert(
                html_digest,
                (html_bytes, Some("text/html; charset=utf-8".to_owned())),
            );
            blobs.insert(svg_digest, (svg_bytes, Some("image/svg+xml".to_owned())));
            let entries = vec![
                sample_entry("doc-1", "work", large_digest),
                sample_entry("doc-2", "finance", bad_mime_digest),
            ];
            let memories = vec![
                sample_memory(
                    "mem-1",
                    FactScope::Space(VaultId::new("work").unwrap()),
                    MemorySyncStatus::Active,
                    Some("fwd-op-1"),
                ),
                sample_memory(
                    "mem-2",
                    FactScope::Personal,
                    MemorySyncStatus::Forgotten,
                    None,
                ),
                sample_memory(
                    "mem-3",
                    FactScope::Space(VaultId::new("work").unwrap()),
                    MemorySyncStatus::Resolved,
                    None,
                ),
            ];
            builder = builder.with_sync(SyncPorts {
                manifest: Arc::new(FakeManifest { entries }),
                memory_feed: Arc::new(FakeMemorySyncFeed {
                    entries: memories,
                    seen_callers: Arc::clone(&seen_memory_callers),
                }),
                blobs: Arc::new(FakeBlobReader { blobs }),
            });
        }
        let hub = builder.build();

        let auth = Arc::new(BearerTokens::new(Arc::clone(&grants) as Arc<dyn GrantStore>));
        let app = router(hub, auth, OriginHostPolicy::loopback());

        Self {
            app,
            grants,
            seen_memory_callers,
            sync_token,
            sync_digest,
            work_only_sync_token,
            read_only_no_sync_token,
            spoke_token,
            no_read_token,
            large_digest,
            large_bytes,
            bad_mime_digest,
            html_digest,
            svg_digest,
        }
    }

    async fn get(
        &self,
        uri: &str,
        host: &str,
        origin: Option<&str>,
        token: Option<&str>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut builder = Request::builder().method("GET").uri(uri);
        builder = builder.header(header::HOST, host);
        if let Some(o) = origin {
            builder = builder.header(header::ORIGIN, o);
        }
        if let Some(t) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = builder.body(Body::empty()).unwrap();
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
}

#[tokio::test]
async fn get_blob_streams_large_payload_enforces_security_headers_and_sync_cap() {
    let h = PullSyncHarness::new(true);
    let uri = format!("/v1/blobs/{}", h.large_digest);

    let (status, headers, body) = h
        .get(&uri, "127.0.0.1:7420", None, Some(&h.sync_token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, h.large_bytes);
    assert_eq!(
        headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()),
        Some(h.large_bytes.len().to_string().as_str())
    );
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some("attachment")
    );
    assert_eq!(
        headers
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, no-store")
    );

    // Active web MIME types (HTML, SVG) downgrade to application/octet-stream and
    // always include Content-Disposition: attachment + X-Content-Type-Options: nosniff.
    for active_digest in [h.html_digest, h.svg_digest] {
        let (status, headers, _) = h
            .get(
                &format!("/v1/blobs/{active_digest}"),
                "127.0.0.1:7420",
                None,
                Some(&h.sync_token),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/octet-stream")
        );
        assert_eq!(
            headers
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment")
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
    }

    // Invalid MIME header value falls back safely to application/octet-stream.
    let (status, headers, _) = h
        .get(
            &format!("/v1/blobs/{}", h.bad_mime_digest),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );

    // Missing/out-of-scope -> 404.
    let (status, _, _) = h
        .get(
            &format!("/v1/blobs/{}", digest_of(b"missing")),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Invalid hex -> 400.
    let (status, _, _) = h
        .get(
            "/v1/blobs/NOTHEX",
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Plain read_only (no Sync), write-only spoke, search-only, bad Host/Origin -> 403.
    for token in [&h.read_only_no_sync_token, &h.spoke_token, &h.no_read_token] {
        assert_eq!(
            h.get(&uri, "127.0.0.1:7420", None, Some(token)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        h.get(&uri, "evil.example", None, Some(&h.sync_token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(
            &uri,
            "127.0.0.1:7420",
            Some("https://evil.example"),
            Some(&h.sync_token)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Unauthenticated & revoked -> 401.
    let (status, headers, _) = h.get(&uri, "127.0.0.1:7420", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok()),
        Some("Bearer")
    );
    h.grants.revoke(&h.sync_digest);
    assert_eq!(
        h.get(&uri, "127.0.0.1:7420", None, Some(&h.sync_token))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    // Unwired hub -> 501 Not Implemented.
    let unwired = PullSyncHarness::new(false);
    assert_eq!(
        unwired
            .get(
                &format!("/v1/blobs/{}", unwired.large_digest),
                "127.0.0.1:7420",
                None,
                Some(&unwired.sync_token),
            )
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}

#[tokio::test]
async fn get_sync_documents_paginates_filters_and_requires_sync_cap() {
    let h = PullSyncHarness::new(true);

    let (status, _, body) = h
        .get(
            "/v1/sync/documents?limit=1",
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page1: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page1["hubInstanceId"], "inst-hub");
    assert_eq!(page1["watermark"], "wm-docs-1");
    assert_eq!(page1["items"].as_array().unwrap().len(), 1);
    assert_eq!(page1["items"][0]["documentId"], "doc-1");
    assert_eq!(page1["items"][0]["vaults"][0]["sensitivity"], "personal");
    assert!(page1["items"][0]["provenance"]["observedAt"].is_string());
    let next_cursor = page1["nextCursor"].as_str().unwrap();

    let (status, _, body) = h
        .get(
            &format!("/v1/sync/documents?limit=1&cursor={next_cursor}"),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page2: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page2["items"][0]["documentId"], "doc-2");
    assert!(page2.get("nextCursor").is_none());

    let (status, _, body) = h
        .get(
            "/v1/sync/documents?vault=work&vault=missing",
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let filtered: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["items"][0]["documentId"], "doc-1");

    // Plain read_only (no Sync) -> 403; forbidden vault -> 403.
    assert_eq!(
        h.get(
            "/v1/sync/documents",
            "127.0.0.1:7420",
            None,
            Some(&h.read_only_no_sync_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(
            "/v1/sync/documents?vault=finance",
            "127.0.0.1:7420",
            None,
            Some(&h.work_only_sync_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    for bad_uri in [
        "/v1/sync/documents?limit=0",
        &format!("/v1/sync/documents?limit={}", MAX_MANIFEST_LIMIT + 1),
        "/v1/sync/documents?limit=abc",
        "/v1/sync/documents?limit=1&limit=2",
        "/v1/sync/documents?cursor=",
        "/v1/sync/documents?cursor=bad",
        "/v1/sync/documents?vault=",
        "/v1/sync/documents?unknown=1",
    ] {
        assert_eq!(
            h.get(bad_uri, "127.0.0.1:7420", None, Some(&h.sync_token))
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "expected 400 for {bad_uri}"
        );
    }

    assert_eq!(
        h.get("/v1/sync/documents", "127.0.0.1:7420", None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    let unwired = PullSyncHarness::new(false);
    assert_eq!(
        unwired
            .get(
                "/v1/sync/documents",
                "127.0.0.1:7420",
                None,
                Some(&unwired.sync_token),
            )
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}

#[tokio::test]
async fn get_sync_memories_paginates_tombstones_and_requires_sync_cap() {
    let h = PullSyncHarness::new(true);

    // Page 1 returns active space memory with camelCase scope/validity/originOperationId.
    let (status, _, body) = h
        .get(
            "/v1/sync/memories?limit=1",
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page1: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page1["hubInstanceId"], "inst-hub");
    assert_eq!(page1["watermark"], "wm-mem-1");
    assert_eq!(page1["scopeSummary"]["includePersonalMemory"], true);
    assert_eq!(
        page1["scopeSummary"]["accessibleVaults"],
        serde_json::json!(["work"])
    );
    assert_eq!(page1["items"].as_array().unwrap().len(), 1);
    let first = &page1["items"][0];
    assert_eq!(first["id"], "mem-1");
    assert_eq!(first["status"], "active");
    assert_eq!(first["scope"]["kind"], "space");
    assert_eq!(first["scope"]["vaultId"], "work");
    assert_eq!(first["originOperationId"], "fwd-op-1");
    assert!(first["validity"]["validFrom"].is_string());
    assert!(first["validity"]["verifiedAt"].is_string());
    let next_cursor = page1["nextCursor"].as_str().unwrap();

    // Page 2 returns explicit forgotten personal tombstone.
    let (status, _, body) = h
        .get(
            &format!("/v1/sync/memories?limit=1&cursor={next_cursor}"),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page2: Value = serde_json::from_slice(&body).unwrap();
    let second = &page2["items"][0];
    assert_eq!(second["id"], "mem-2");
    assert_eq!(second["status"], "forgotten");
    assert_eq!(second["scope"]["kind"], "personal");
    assert!(second["originOperationId"].is_null());
    let next_cursor_2 = page2["nextCursor"].as_str().unwrap();

    // Page 3 returns resolved status cleanly and omits nextCursor at EOF.
    let (status, _, body) = h
        .get(
            &format!("/v1/sync/memories?limit=1&cursor={next_cursor_2}"),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page3: Value = serde_json::from_slice(&body).unwrap();
    let third = &page3["items"][0];
    assert_eq!(third["id"], "mem-3");
    assert_eq!(third["status"], "resolved");
    assert!(page3.get("nextCursor").is_none());

    // Authenticated ClientId was forwarded into MemorySyncFeed on all 3 calls.
    let callers = h.seen_memory_callers.lock().unwrap().clone();
    assert_eq!(callers, vec!["sync-client", "sync-client", "sync-client"]);

    // Plain read_only (without Sync), write-only spoke, and forbidden vault -> 403.
    assert_eq!(
        h.get(
            "/v1/sync/memories",
            "127.0.0.1:7420",
            None,
            Some(&h.read_only_no_sync_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(
            "/v1/sync/memories",
            "127.0.0.1:7420",
            None,
            Some(&h.spoke_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(
            "/v1/sync/memories?vault=finance",
            "127.0.0.1:7420",
            None,
            Some(&h.work_only_sync_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Invalid limit/unknown param -> 400.
    assert_eq!(
        h.get(
            &format!("/v1/sync/memories?limit={}", MAX_MEMORY_SYNC_LIMIT + 1),
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.get(
            "/v1/sync/memories?bogus=1",
            "127.0.0.1:7420",
            None,
            Some(&h.sync_token),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Unauthenticated -> 401.
    assert_eq!(
        h.get("/v1/sync/memories", "127.0.0.1:7420", None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    // Unwired hub -> 501.
    let unwired = PullSyncHarness::new(false);
    assert_eq!(
        unwired
            .get(
                "/v1/sync/memories",
                "127.0.0.1:7420",
                None,
                Some(&unwired.sync_token),
            )
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}
