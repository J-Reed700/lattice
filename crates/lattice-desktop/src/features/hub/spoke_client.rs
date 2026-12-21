//! Spoke HTTP client for uploading documents to a Lattice Memory Hub.
//!
//! Sequence per document (design §10):
//! 1. `HEAD <hub>/v1/blobs/{sha256}`
//! 2. On `404`: stream file from disk in 64 KiB chunks via `PUT <hub>/v1/blobs/{sha256}`
//!    (zero full-file buffering in RAM).
//! 3. On `200` (deduplicated) or successful `PUT`: call `POST <hub>/mcp` JSON-RPC
//!    `tools/call` `import` with metadata and parse `ImportReceipt`.

use crate::features::hub::repository::pull_sync_store::{
    RemoteManifestDoc, RemoteMemorySyncEntry, RemoteVaultSummary,
};
use futures::stream::try_unfold;
use lattice_hub::domain::{
    ContentDigest, FactScope, ImportMeta, ImportReceipt, ProposeRequest, Sensitivity, Trust,
    BLOB_STREAM_BUFFER_BYTES,
};
use reqwest::header::{HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{redirect, Client, Response, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use zeroize::Zeroizing;

/// Connect timeout applied to spoke-to-hub requests.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-request transfer timeout for HEAD/MCP calls and streaming PUT/GET transfers.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);
/// Protocol version negotiated with the hub over Streamable HTTP.
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
/// Maximum HTTP JSON-RPC / error response body read into memory (matches the
/// 1 MiB MCP Streamable HTTP body bound and guards against misbehaving proxies).
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum HTTP manifest page JSON body read into memory (4 MiB protocol bound
/// sized for `MAX_MANIFEST_LIMIT = 200` metadata entries).
const MAX_MANIFEST_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Errors returned by [`SpokeHttpClient`].
#[derive(Debug, Error)]
pub enum SpokeError {
    #[error("invalid hub URL: {0}")]
    InvalidUrl(String),
    #[error("invalid bearer token header")]
    InvalidToken,
    #[error("local file error: {0}")]
    Io(String),
    #[error("HTTP transport error: {0}")]
    Transport(String),
    #[error("hub rejected authentication (HTTP 401)")]
    Unauthorized,
    #[error("hub denied permission (HTTP 403): {0}")]
    Forbidden(String),
    #[error("hub rejected upload (HTTP {status}): {body}")]
    HttpStatus { status: u16, body: String },
    #[error("hub {tool} tool returned error ({code}): {message}")]
    Tool {
        tool: String,
        code: String,
        message: String,
    },
    #[error("unexpected hub response: {0}")]
    Protocol(String),
}

impl SpokeError {
    /// Returns `true` when retrying later may succeed (network outage, 5xx, 429).
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::HttpStatus { status, .. } => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

/// Outcome of uplinking a document to the hub.
#[derive(Debug, Clone)]
pub struct UplinkOutcome {
    /// Receipt returned by the hub's `import` tool.
    pub receipt: ImportReceipt,
    /// `true` when `HEAD` returned `200` and the `PUT` upload was skipped.
    pub deduplicated: bool,
}

/// Outcome of forwarding a spoke memory fact via `tools/call` `remember`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokeRememberOutcome {
    /// `"queued"` or `"applied"`.
    pub disposition: String,
    /// Proposal ID when queued.
    pub proposal_id: Option<String>,
    /// Applied memory fact ID when auto-accepted.
    pub memory_id: Option<String>,
    /// `true` when the hub recognized this `operation_id` as an idempotent retry.
    pub already_existed: bool,
    /// Optional queue reason returned by the hub.
    pub queue_reason: Option<String>,
}

/// One page returned by `GET /v1/sync/documents`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteManifestPage {
    pub hub_instance_id: String,
    pub items: Vec<RemoteManifestDoc>,
    pub next_cursor: Option<String>,
}

/// One page returned by `GET /v1/sync/memories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMemorySyncPage {
    pub hub_instance_id: String,
    pub items: Vec<RemoteMemorySyncEntry>,
    pub next_cursor: Option<String>,
}

fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim_start_matches('[').trim_end_matches(']');
    if normalized.eq_ignore_ascii_case("localhost") {
        return true;
    }
    normalized
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// HTTP client pushing local spoke files to a hub without loading them into RAM.
#[derive(Clone)]
pub struct SpokeHttpClient {
    base_url: Url,
    token: Zeroizing<String>,
    http: Client,
}

impl SpokeHttpClient {
    /// Constructs a spoke client pointing at `hub_url` using `bearer_token`.
    ///
    /// Refuses sending bearer tokens over plain `http://` to non-loopback hosts.
    pub fn new(hub_url: Url, bearer_token: Zeroizing<String>) -> Result<Self, SpokeError> {
        Self::build(hub_url, bearer_token, false)
    }

    /// Constructs a spoke client explicitly opting in to plain `http://` for
    /// non-loopback hosts (e.g., trusted private LAN / test proxy).
    pub fn new_allowing_insecure_http(
        hub_url: Url,
        bearer_token: Zeroizing<String>,
    ) -> Result<Self, SpokeError> {
        Self::build(hub_url, bearer_token, true)
    }

    fn build(
        hub_url: Url,
        bearer_token: Zeroizing<String>,
        allow_insecure_http: bool,
    ) -> Result<Self, SpokeError> {
        match hub_url.scheme() {
            "https" => {}
            "http" => {
                let host = hub_url.host_str().unwrap_or_default();
                if !allow_insecure_http && !is_loopback_host(host) {
                    return Err(SpokeError::InvalidUrl(format!(
                        "refusing to send bearer token over insecure http:// to non-loopback host '{host}'; use https://"
                    )));
                }
            }
            _ => {
                return Err(SpokeError::InvalidUrl(
                    "hub URL scheme must be http or https".into(),
                ));
            }
        }
        if !hub_url.username().is_empty() || hub_url.password().is_some() {
            return Err(SpokeError::InvalidUrl(
                "hub URL must not embed credentials".into(),
            ));
        }
        if bearer_token.trim().is_empty() {
            return Err(SpokeError::InvalidToken);
        }
        // Validate header value up front without logging the token.
        let _ = build_auth_header(&bearer_token)?;

        let http = Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|err| SpokeError::Transport(err.to_string()))?;

        Ok(Self {
            base_url: hub_url,
            token: bearer_token,
            http,
        })
    }

    /// Resolves `suffix` relative to `base_url`'s path, preserving any
    /// reverse-proxy prefix (and stripping a trailing `/mcp` if configured).
    pub(crate) fn endpoint(&self, suffix: &str) -> Result<Url, SpokeError> {
        let mut url = self.base_url.clone();
        url.set_query(None);
        url.set_fragment(None);
        let base_path = url.path().trim_end_matches('/');
        let base_path = base_path.strip_suffix("/mcp").unwrap_or(base_path);
        let suffix = suffix.trim_start_matches('/');
        if base_path.is_empty() {
            url.set_path(&format!("/{suffix}"));
        } else {
            url.set_path(&format!("{base_path}/{suffix}"));
        }
        Ok(url)
    }

    /// Streams `path` to compute its SHA-256 digest without buffering the file.
    pub async fn hash_file(path: &Path) -> Result<ContentDigest, SpokeError> {
        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|err| SpokeError::Io(format!("failed to open {}: {err}", path.display())))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
        loop {
            let n = file.read(&mut buf).await.map_err(|err| {
                SpokeError::Io(format!("failed to read {}: {err}", path.display()))
            })?;
            if n == 0 {
                break;
            }
            if let Some(chunk) = buf.get(..n) {
                hasher.update(chunk);
            }
        }
        let digest: [u8; 32] = hasher.finalize().into();
        Ok(ContentDigest::from_bytes(digest))
    }

    /// Checks whether the hub already holds `sha256` in this spoke's scope.
    pub async fn head_blob(&self, sha256: &ContentDigest) -> Result<bool, SpokeError> {
        let url = self.endpoint(&format!("/v1/blobs/{}", sha256.to_hex()))?;
        let auth = build_auth_header(&self.token)?;
        let resp = self
            .http
            .head(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        match resp.status() {
            StatusCode::OK => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            StatusCode::UNAUTHORIZED => Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => Err(SpokeError::Forbidden("head_blob forbidden".into())),
            status => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                Err(SpokeError::HttpStatus {
                    status: status.as_u16(),
                    body,
                })
            }
        }
    }

    /// Streams `path` to `PUT /v1/blobs/{sha256}` in 64 KiB chunks.
    pub async fn put_blob_file(
        &self,
        path: &Path,
        sha256: &ContentDigest,
    ) -> Result<(), SpokeError> {
        let url = self.endpoint(&format!("/v1/blobs/{}", sha256.to_hex()))?;
        let auth = build_auth_header(&self.token)?;
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|err| SpokeError::Io(format!("failed to open {}: {err}", path.display())))?;
        let metadata = file
            .metadata()
            .await
            .map_err(|err| SpokeError::Io(format!("failed to stat {}: {err}", path.display())))?;
        let stream = try_unfold(file, |mut file| async move {
            let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
            let read_len = file.read(&mut buf).await?;
            if read_len == 0 {
                Ok::<Option<(Vec<u8>, tokio::fs::File)>, std::io::Error>(None)
            } else {
                buf.truncate(read_len);
                Ok(Some((buf, file)))
            }
        });
        let body = reqwest::Body::wrap_stream(stream);

        let resp = self
            .http
            .put(url)
            .header(AUTHORIZATION, auth)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(reqwest::header::CONTENT_LENGTH, metadata.len())
            .body(body)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(()),
            StatusCode::UNAUTHORIZED => Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                Err(SpokeError::Forbidden(body))
            }
            status => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                Err(SpokeError::HttpStatus {
                    status: status.as_u16(),
                    body,
                })
            }
        }
    }

    /// Invokes a named MCP tool over stateless Streamable HTTP and returns its
    /// `structuredContent` payload (bounded to [`MAX_RESPONSE_BYTES`]).
    async fn call_mcp_tool(
        &self,
        tool_name: &str,
        args: serde_json::Map<String, Value>,
    ) -> Result<Value, SpokeError> {
        let url = self.endpoint("/mcp")?;
        let auth = build_auth_header(&self.token)?;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": Value::Object(args),
            }
        });

        let resp = self
            .http
            .post(url)
            .header(AUTHORIZATION, auth)
            .header(CONTENT_TYPE, "application/json")
            .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION)
            .json(&payload)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        match resp.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::Forbidden(body));
            }
            status => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::HttpStatus {
                    status: status.as_u16(),
                    body,
                });
            }
        }

        let raw_bytes = read_bounded_bytes(resp, MAX_RESPONSE_BYTES).await?;
        let envelope: Value = serde_json::from_slice(&raw_bytes)
            .map_err(|err| SpokeError::Protocol(format!("invalid JSON-RPC response: {err}")))?;

        if let Some(err) = envelope.get("error") {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error")
                .to_owned();
            return Err(SpokeError::Tool {
                tool: tool_name.to_owned(),
                code: "jsonrpc_error".to_owned(),
                message,
            });
        }

        let result = envelope
            .get("result")
            .ok_or_else(|| SpokeError::Protocol("missing JSON-RPC result".into()))?;

        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let structured = result.get("structuredContent");
            let code = structured
                .and_then(|s| s.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("tool_error")
                .to_owned();
            let message = structured
                .and_then(|s| s.get("message"))
                .and_then(Value::as_str)
                .or_else(|| {
                    result
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|item| item.get("text"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("hub tool failed")
                .to_owned();
            return Err(SpokeError::Tool {
                tool: tool_name.to_owned(),
                code,
                message,
            });
        }

        result.get("structuredContent").cloned().ok_or_else(|| {
            SpokeError::Protocol(format!("{tool_name} result missing structuredContent"))
        })
    }

    /// Invokes the hub's `import` MCP tool over stateless Streamable HTTP.
    pub async fn call_import(
        &self,
        sha256: &ContentDigest,
        meta: &ImportMeta,
    ) -> Result<ImportReceipt, SpokeError> {
        let mut args = serde_json::Map::new();
        args.insert("sha256".to_owned(), Value::String(sha256.to_hex()));
        args.insert(
            "filename".to_owned(),
            Value::String(meta.filename.as_str().to_owned()),
        );
        if let Some(ref mime) = meta.mime_type {
            args.insert("mimeType".to_owned(), Value::String(mime.clone()));
        }
        if let Some(ref vault) = meta.target_vault {
            args.insert("vault".to_owned(), Value::String(vault.as_str().to_owned()));
        }
        if let Some(ref title) = meta.title {
            args.insert("title".to_owned(), Value::String(title.clone()));
        }
        if let Some(ref source_url) = meta.source_url {
            args.insert("sourceUrl".to_owned(), Value::String(source_url.clone()));
        }

        let structured = self.call_mcp_tool("import", args).await?;

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct WireImportReceipt {
            document: lattice_hub::domain::DocumentRef,
            vault: Option<lattice_hub::domain::VaultId>,
            already_existed: bool,
            indexing_queued: bool,
        }

        let wire: WireImportReceipt = serde_json::from_value(structured)
            .map_err(|err| SpokeError::Protocol(format!("invalid ImportReceipt payload: {err}")))?;
        Ok(ImportReceipt {
            document: wire.document,
            vault: wire.vault,
            already_existed: wire.already_existed,
            indexing_queued: wire.indexing_queued,
        })
    }

    /// Invokes the hub's `remember` MCP tool with a deterministic `operation_id`.
    pub async fn remember(&self, req: &ProposeRequest) -> Result<SpokeRememberOutcome, SpokeError> {
        let mut args = serde_json::Map::new();
        args.insert(
            "operationId".to_owned(),
            Value::String(req.operation_id.as_str().to_owned()),
        );
        args.insert("statement".to_owned(), Value::String(req.statement.clone()));
        args.insert(
            "kind".to_owned(),
            Value::String(req.kind.as_str().to_owned()),
        );
        match &req.scope {
            FactScope::Personal => {
                args.insert("scope".to_owned(), Value::String("personal".to_owned()));
            }
            FactScope::Space(vault) => {
                args.insert("scope".to_owned(), Value::String("space".to_owned()));
                args.insert("vault".to_owned(), Value::String(vault.as_str().to_owned()));
            }
        }
        if let Some(valid_from) = req.validity.valid_from {
            args.insert(
                "validFrom".to_owned(),
                Value::String(valid_from.to_rfc3339()),
            );
        }
        if let Some(valid_until) = req.validity.valid_until {
            args.insert(
                "validUntil".to_owned(),
                Value::String(valid_until.to_rfc3339()),
            );
        }
        if !req.evidence.is_empty() {
            let evidence: Vec<Value> = req
                .evidence
                .iter()
                .map(|item| {
                    let mut entry = serde_json::Map::new();
                    entry.insert(
                        "documentId".to_owned(),
                        Value::String(item.document_id.clone()),
                    );
                    if let Some(ref pid) = item.passage_id {
                        entry.insert(
                            "passageId".to_owned(),
                            Value::String(pid.as_str().to_owned()),
                        );
                    }
                    if let Some(ref quote) = item.quote {
                        entry.insert("quote".to_owned(), Value::String(quote.clone()));
                    }
                    Value::Object(entry)
                })
                .collect();
            args.insert("evidence".to_owned(), Value::Array(evidence));
        }

        let structured = self.call_mcp_tool("remember", args).await?;
        let disposition = structured
            .get("disposition")
            .and_then(Value::as_str)
            .ok_or_else(|| SpokeError::Protocol("remember response missing disposition".into()))?
            .to_owned();
        let proposal_id = structured
            .get("proposalId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let memory_id = structured
            .get("fact")
            .and_then(|fact| fact.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let already_existed = structured
            .get("alreadyExisted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let queue_reason = structured
            .get("queueReason")
            .and_then(Value::as_str)
            .map(str::to_owned);

        Ok(SpokeRememberOutcome {
            disposition,
            proposal_id,
            memory_id,
            already_existed,
            queue_reason,
        })
    }

    /// Executes the full deduplicated spoke uplink sequence:
    /// `HEAD` → conditional streaming `PUT` → `import`.
    pub async fn uplink_file(
        &self,
        path: &Path,
        sha256: &ContentDigest,
        meta: &ImportMeta,
    ) -> Result<UplinkOutcome, SpokeError> {
        let deduplicated = self.head_blob(sha256).await?;
        if !deduplicated {
            self.put_blob_file(path, sha256).await?;
        }
        let receipt = self.call_import(sha256, meta).await?;
        Ok(UplinkOutcome {
            receipt,
            deduplicated,
        })
    }

    /// Shared GET + status check + bounded JSON envelope parser for `/v1/sync/*`.
    async fn get_sync_page_envelope(
        &self,
        path: &str,
        label: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(String, Vec<Value>, Option<String>), SpokeError> {
        let mut url = self.endpoint(path)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("limit", &limit.to_string());
            if let Some(cur) = cursor {
                pairs.append_pair("cursor", cur);
            }
        }
        let auth = build_auth_header(&self.token)?;
        let resp = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        match resp.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::Forbidden(body));
            }
            status => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::HttpStatus {
                    status: status.as_u16(),
                    body,
                });
            }
        }

        let raw_bytes = read_bounded_bytes(resp, MAX_MANIFEST_RESPONSE_BYTES).await?;
        let payload: Value = serde_json::from_slice(&raw_bytes)
            .map_err(|err| SpokeError::Protocol(format!("invalid {label} JSON: {err}")))?;

        let hub_instance_id = payload
            .get("hubInstanceId")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| SpokeError::Protocol(format!("{label} missing hubInstanceId")))?
            .to_owned();
        let next_cursor = payload
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let items = payload
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| SpokeError::Protocol(format!("{label} missing items array")))?;

        Ok((hub_instance_id, items, next_cursor))
    }

    /// Fetches one keyset-paginated document manifest page (`GET /v1/sync/documents`).
    pub async fn fetch_manifest_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<RemoteManifestPage, SpokeError> {
        let (hub_instance_id, items_arr, next_cursor) = self
            .get_sync_page_envelope("/v1/sync/documents", "manifest", cursor, limit)
            .await?;
        let mut items = Vec::with_capacity(items_arr.len());
        for entry in &items_arr {
            items.push(parse_manifest_doc(entry, &hub_instance_id)?);
        }
        Ok(RemoteManifestPage {
            hub_instance_id,
            items,
            next_cursor,
        })
    }

    /// Streams `GET /v1/blobs/{sha256}` into `dest_part` in 64 KiB chunks,
    /// enforcing `max_bytes`, verifying SHA-256 incrementally, and fsyncing
    /// before returning the exact byte count written.
    pub async fn download_blob_to_file(
        &self,
        sha256: &ContentDigest,
        dest_part: &Path,
        max_bytes: u64,
    ) -> Result<u64, SpokeError> {
        let url = self.endpoint(&format!("/v1/blobs/{}", sha256.to_hex()))?;
        let auth = build_auth_header(&self.token)?;
        let mut resp = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        match resp.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::Forbidden(body));
            }
            status => {
                let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
                return Err(SpokeError::HttpStatus {
                    status: status.as_u16(),
                    body,
                });
            }
        }

        if let Some(len) = resp.content_length() {
            if len > max_bytes {
                return Err(SpokeError::Protocol(format!(
                    "blob exceeds max allowed size ({len} > {max_bytes} bytes)"
                )));
            }
        }

        if let Some(parent) = dest_part.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|err| {
                SpokeError::Io(format!("failed to create {}: {err}", parent.display()))
            })?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest_part)
            .await
            .map_err(|err| {
                SpokeError::Io(format!("failed to create {}: {err}", dest_part.display()))
            })?;

        let mut hasher = Sha256::new();
        let mut written: u64 = 0;
        let write_result: Result<(), SpokeError> = async {
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?
            {
                let chunk_len = u64::try_from(chunk.len())
                    .map_err(|_| SpokeError::Protocol("chunk length overflows u64".into()))?;
                let next_written = written.saturating_add(chunk_len);
                if next_written > max_bytes {
                    return Err(SpokeError::Protocol(format!(
                        "blob download exceeded {max_bytes} byte limit"
                    )));
                }
                hasher.update(&chunk);
                file.write_all(&chunk).await.map_err(|err| {
                    SpokeError::Io(format!("failed to write {}: {err}", dest_part.display()))
                })?;
                written = next_written;
            }
            let computed: [u8; 32] = hasher.finalize().into();
            if computed != *sha256.as_bytes() {
                return Err(SpokeError::Protocol(
                    "downloaded blob SHA-256 mismatch".into(),
                ));
            }
            file.sync_all().await.map_err(|err| {
                SpokeError::Io(format!("failed to fsync {}: {err}", dest_part.display()))
            })?;
            Ok(())
        }
        .await;

        drop(file);
        if let Err(err) = write_result {
            let _ = tokio::fs::remove_file(dest_part).await;
            return Err(err);
        }
        Ok(written)
    }

    /// Fetches one keyset-paginated tombstone-capable memory sync page
    /// (`GET /v1/sync/memories`). Requires `Capability::Sync`.
    pub async fn fetch_memory_sync_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<RemoteMemorySyncPage, SpokeError> {
        let (hub_instance_id, items_arr, next_cursor) = self
            .get_sync_page_envelope("/v1/sync/memories", "memory sync", cursor, limit)
            .await?;
        let mut items = Vec::with_capacity(items_arr.len());
        for entry in &items_arr {
            items.push(parse_remote_memory_sync_entry(entry)?);
        }
        Ok(RemoteMemorySyncPage {
            hub_instance_id,
            items,
            next_cursor,
        })
    }
}

fn parse_remote_memory_sync_entry(entry: &Value) -> Result<RemoteMemorySyncEntry, SpokeError> {
    let required_str = |obj: &Value, field: &str| -> Result<String, SpokeError> {
        obj.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SpokeError::Protocol(format!("memory sync entry missing '{field}'")))
    };
    let id = required_str(entry, "id")?;
    let statement = required_str(entry, "statement")?;
    let kind = required_str(entry, "kind")?;
    let status = required_str(entry, "status")?;
    let created_at = required_str(entry, "createdAt")?;
    let updated_at = required_str(entry, "updatedAt")?;
    let origin_operation_id = entry
        .get("originOperationId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);

    let scope = entry
        .get("scope")
        .ok_or_else(|| SpokeError::Protocol("memory sync entry missing 'scope'".into()))?;
    let scope_kind = required_str(scope, "kind")?;
    let vault_id = match scope_kind.as_str() {
        "personal" => None,
        "space" => Some(required_str(scope, "vaultId")?),
        other => {
            return Err(SpokeError::Protocol(format!(
                "unsupported memory sync scope '{other}'"
            )));
        }
    };

    let validity = entry.get("validity");
    let valid_from = validity
        .and_then(|v| v.get("validFrom"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let valid_until = validity
        .and_then(|v| v.get("validUntil"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let verified_at = validity
        .and_then(|v| v.get("verifiedAt"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(RemoteMemorySyncEntry {
        id,
        statement,
        kind,
        scope_kind,
        vault_id,
        status,
        valid_from,
        valid_until,
        verified_at,
        origin_operation_id,
        created_at,
        updated_at,
    })
}

async fn read_bounded_bytes(mut resp: Response, max_bytes: usize) -> Result<Vec<u8>, SpokeError> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(SpokeError::Protocol(format!(
                "hub response exceeded {max_bytes} byte limit"
            )));
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(SpokeError::Protocol(format!(
                "hub response exceeded {max_bytes} byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn read_bounded_text(mut resp: Response, max_bytes: usize) -> String {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = max_bytes.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        if let Some(slice) = chunk.get(..take) {
            out.extend_from_slice(slice);
        }
        if take < chunk.len() {
            break;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_manifest_doc(
    entry: &Value,
    fallback_instance: &str,
) -> Result<RemoteManifestDoc, SpokeError> {
    let required_str = |obj: &Value, field: &str| -> Result<String, SpokeError> {
        obj.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SpokeError::Protocol(format!("manifest entry missing '{field}'")))
    };
    let document_id = required_str(entry, "documentId")?;
    let sha256 = required_str(entry, "sha256")?;
    let filename = required_str(entry, "filename")?;
    let title = entry
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&filename)
        .to_owned();
    let mime_type = entry
        .get("mimeType")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let source_url = entry
        .get("sourceUrl")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let size_bytes = entry.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
    let created_at = required_str(entry, "createdAt")?;
    let updated_at = required_str(entry, "updatedAt")?;

    let mut vaults = Vec::new();
    if let Some(arr) = entry.get("vaults").and_then(Value::as_array) {
        for v in arr {
            let id = required_str(v, "id")?;
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let sens_raw = required_str(v, "sensitivity")?;
            let sensitivity = Sensitivity::from_str(&sens_raw).map_err(|err| {
                SpokeError::Protocol(format!("invalid vault sensitivity '{sens_raw}': {err}"))
            })?;
            vaults.push(RemoteVaultSummary {
                id,
                name,
                sensitivity,
            });
        }
    }

    let prov = entry.get("provenance");
    let provenance_instance = prov
        .and_then(|p| p.get("instance"))
        .and_then(Value::as_str)
        .unwrap_or(fallback_instance)
        .to_owned();
    let provenance_client = prov
        .and_then(|p| p.get("client"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let provenance_trust = match prov.and_then(|p| p.get("trust")).and_then(Value::as_str) {
        Some("owner") => Trust::Owner,
        Some("client") => Trust::Client,
        _ => Trust::Untrusted,
    };
    let provenance_observed_at = prov
        .and_then(|p| p.get("observedAt"))
        .and_then(Value::as_str)
        .unwrap_or(&created_at)
        .to_owned();

    Ok(RemoteManifestDoc {
        document_id,
        sha256,
        filename,
        title,
        mime_type,
        source_url,
        size_bytes,
        vaults,
        provenance_instance,
        provenance_client,
        provenance_trust,
        provenance_observed_at,
        created_at,
        updated_at,
    })
}

fn build_auth_header(token: &Zeroizing<String>) -> Result<HeaderValue, SpokeError> {
    let raw = Zeroizing::new(format!("Bearer {}", token.as_str()));
    let mut header = HeaderValue::from_str(raw.as_str()).map_err(|_| SpokeError::InvalidToken)?;
    header.set_sensitive(true);
    Ok(header)
}
