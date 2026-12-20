//! Golden HTTP tests for P3.5 pull-sync endpoints (`GET /v1/blobs/{sha256}` and
//! `GET /v1/sync/documents`).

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
    AuditEntry, BlobDownload, Capability, CapabilitySet, ClientId, ContentDigest, Cursor, Grant,
    GrantableSensitivity, HubError, HubResult, ImportFilename, InstanceId, ListPage, ManifestEntry,
    ManifestQuery, MemoryFact, MemoryId, Passage, PassageQuery, Provenance, RecallQuery,
    SearchPage, SourceRef, SourceText, TokenDigest, Trust, VaultId, VaultSelector, VaultSummary,
    MAX_MANIFEST_LIMIT,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{
    AuditLog, BlobReader, DocumentManifest, GrantStore, MemoryRecall, PassageSearch, SourceReader,
};
use lattice_hub::Hub;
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
        Ok(ListPage::new(items, next))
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

struct PullSyncHarness {
    app: axum::Router,
    grants: Arc<InMemoryGrants>,
    reader_token: String,
    reader_digest: TokenDigest,
    work_only_token: String,
    spoke_token: String,
    no_read_token: String,
    large_digest: ContentDigest,
    large_bytes: Vec<u8>,
    bad_mime_digest: ContentDigest,
}

impl PullSyncHarness {
    fn new(wired: bool) -> Self {
        let grants = Arc::new(InMemoryGrants::default());
        let (reader_token, reader_digest) = generate_bearer_token();
        let (work_only_token, work_digest) = generate_bearer_token();
        let (spoke_token, spoke_digest) = generate_bearer_token();
        let (no_read_token, no_read_digest) = generate_bearer_token();

        grants.insert(
            reader_digest,
            "sync-client",
            Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
        );
        grants.insert(
            work_digest,
            "work-reader",
            Grant::read_only(
                VaultSelector::only([VaultId::new("work").unwrap()]),
                GrantableSensitivity::PERSONAL,
            ),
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

        let mut hub = Hub::with_defaults(
            Arc::new(EmptySearch),
            Arc::new(EmptyReader),
            Arc::new(EmptyRecall),
            Arc::new(NoopAudit),
        )
        .with_instance_id(InstanceId::new("inst-hub").unwrap());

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
            let entries = vec![
                sample_entry("doc-1", "work", large_digest),
                sample_entry("doc-2", "finance", bad_mime_digest),
            ];
            hub = hub
                .with_document_manifest(Arc::new(FakeManifest { entries }))
                .with_blob_reader(Arc::new(FakeBlobReader { blobs }));
        }

        let auth = Arc::new(BearerTokens::new(Arc::clone(&grants) as Arc<dyn GrantStore>));
        let app = router(hub, auth, OriginHostPolicy::loopback());

        Self {
            app,
            grants,
            reader_token,
            reader_digest,
            work_only_token,
            spoke_token,
            no_read_token,
            large_digest,
            large_bytes,
            bad_mime_digest,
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
async fn get_blob_streams_large_payload_enforces_security_headers_and_errors() {
    let h = PullSyncHarness::new(true);
    let uri = format!("/v1/blobs/{}", h.large_digest);

    let (status, headers, body) = h
        .get(&uri, "127.0.0.1:7420", None, Some(&h.reader_token))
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

    // Invalid MIME header value falls back safely to application/octet-stream.
    let (status, headers, _) = h
        .get(
            &format!("/v1/blobs/{}", h.bad_mime_digest),
            "127.0.0.1:7420",
            None,
            Some(&h.reader_token),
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
            Some(&h.reader_token),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Invalid hex -> 400.
    let (status, _, _) = h
        .get(
            "/v1/blobs/NOTHEX",
            "127.0.0.1:7420",
            None,
            Some(&h.reader_token),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Write-only spoke -> 403; search-only client -> 403; bad Host/Origin -> 403.
    assert_eq!(
        h.get(&uri, "127.0.0.1:7420", None, Some(&h.spoke_token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(&uri, "127.0.0.1:7420", None, Some(&h.no_read_token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(&uri, "evil.example", None, Some(&h.reader_token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.get(
            &uri,
            "127.0.0.1:7420",
            Some("https://evil.example"),
            Some(&h.reader_token)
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
    h.grants.revoke(&h.reader_digest);
    assert_eq!(
        h.get(&uri, "127.0.0.1:7420", None, Some(&h.reader_token))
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
                Some(&unwired.reader_token),
            )
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}

#[tokio::test]
async fn get_sync_documents_paginates_filters_and_rejects_bad_requests() {
    let h = PullSyncHarness::new(true);

    // Page 1 (limit=1) returns hubInstanceId, camelCase provenance.observedAt, and nextCursor.
    let (status, _, body) = h
        .get(
            "/v1/sync/documents?limit=1",
            "127.0.0.1:7420",
            None,
            Some(&h.reader_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page1: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page1["hubInstanceId"], "inst-hub");
    assert_eq!(page1["items"].as_array().unwrap().len(), 1);
    assert_eq!(page1["items"][0]["documentId"], "doc-1");
    assert_eq!(page1["items"][0]["vaults"][0]["sensitivity"], "personal");
    assert!(page1["items"][0]["provenance"]["observedAt"].is_string());
    let next_cursor = page1["nextCursor"].as_str().unwrap();

    // Page 2 resumes from cursor and omits nextCursor at EOF.
    let (status, _, body) = h
        .get(
            &format!("/v1/sync/documents?limit=1&cursor={next_cursor}"),
            "127.0.0.1:7420",
            None,
            Some(&h.reader_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page2: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
    assert_eq!(page2["items"][0]["documentId"], "doc-2");
    assert!(page2.get("nextCursor").is_none());

    // Repeatable vault filter (allowed for reader_token).
    let (status, _, body) = h
        .get(
            "/v1/sync/documents?vault=work&vault=missing",
            "127.0.0.1:7420",
            None,
            Some(&h.reader_token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let filtered: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["items"][0]["documentId"], "doc-1");

    // Forbidden vault -> 403.
    assert_eq!(
        h.get(
            "/v1/sync/documents?vault=finance",
            "127.0.0.1:7420",
            None,
            Some(&h.work_only_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Invalid query parameters -> 400.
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
            h.get(bad_uri, "127.0.0.1:7420", None, Some(&h.reader_token))
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "expected 400 for {bad_uri}"
        );
    }

    // Auth / policy / origin guards.
    assert_eq!(
        h.get("/v1/sync/documents", "127.0.0.1:7420", None, None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        h.get(
            "/v1/sync/documents",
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
            "/v1/sync/documents",
            "127.0.0.1:7420",
            Some("https://evil.example"),
            Some(&h.reader_token),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Unwired hub -> 501.
    let unwired = PullSyncHarness::new(false);
    assert_eq!(
        unwired
            .get(
                "/v1/sync/documents",
                "127.0.0.1:7420",
                None,
                Some(&unwired.reader_token),
            )
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}
