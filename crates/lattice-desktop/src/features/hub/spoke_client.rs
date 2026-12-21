//! Spoke HTTP client for uploading documents and syncing state with a Lattice Memory Hub.
//!
//! Sequence per document (design §10):
//! 1. `HEAD <hub>/v1/blobs/{sha256}`
//! 2. On `404`: stream file from disk in 64 KiB chunks via `PUT <hub>/v1/blobs/{sha256}`
//!    (zero full-file buffering in RAM).
//! 3. On `200` (deduplicated) or successful `PUT`: call `POST <hub>/mcp` JSON-RPC
//!    `tools/call` `import` with metadata and parse `ImportReceipt`.

use super::spoke_client_wire::{
    auth_header_name, build_auth_header, parse_manifest_doc, parse_proposal_outcome,
    parse_remote_memory_sync_entry, parse_scope_summary, read_bounded_bytes, read_bounded_text,
};
use crate::features::hub::repository::pull_sync_store::{RemoteManifestDoc, RemoteMemorySyncEntry};
use futures::stream::try_unfold;
use lattice_hub::domain::{
    ContentDigest, FactScope, ImportMeta, ImportReceipt, ProposeRequest, ReviseRequest,
    RevisionAction,
};
use lattice_hub::ports::BLOB_STREAM_BUFFER_BYTES;
use reqwest::header::CONTENT_TYPE;
use reqwest::{redirect, Client, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use zeroize::Zeroizing;

/// TCP/TLS connect timeout applied to spoke-to-hub requests (fails fast when
/// the hub host is unreachable or firewalled).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-chunk idle timeout for streaming blob uploads and downloads.
///
/// For `GET` downloads this is enforced by `reqwest`'s `read_timeout` (which
/// resets on every received response chunk). For streaming `PUT` uploads
/// (`reqwest`'s `read_timeout` does NOT reset while transmitting the request
/// body), a dedicated client without `read_timeout` is paired with an explicit
/// chunk-progress watchdog so legitimately slow uploads outlive 60s (up to the
/// hub server's own `HubSettings::upload_timeout`, 10 minutes by default) while
/// stalled sockets abort cleanly after 60s of inactivity.
const IDLE_STREAM_TIMEOUT: Duration = Duration::from_secs(60);
/// Total request timeout applied strictly to small non-streaming metadata
/// calls (`HEAD`, `POST /mcp`, `GET /v1/sync/documents`, `GET /v1/sync/memories`)
/// so a wedged control-plane handler cannot hang a job slot indefinitely.
const METADATA_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Protocol version negotiated with the hub over Streamable HTTP.
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
/// Maximum HTTP JSON-RPC / error response body read into memory (matches the
/// 1 MiB MCP Streamable HTTP body bound and guards against misbehaving proxies).
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum HTTP manifest page JSON body read into memory (4 MiB protocol bound
/// sized for `MAX_MANIFEST_LIMIT = 200` metadata entries).
const MAX_MANIFEST_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum HTTP memory sync page JSON body read into memory (16 MiB, matching
/// `MAX_CHAT_MESSAGE_CHARS`, so a single long hub memory never stalls sync).
const MAX_MEMORY_SYNC_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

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
    #[error("hub resource not found (HTTP 404): {0}")]
    NotFound(String),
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

/// Outcome of forwarding a spoke memory fact via `tools/call` `remember` or `revise`.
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

/// Outcome of withdrawing a pending proposal via `DELETE /v1/proposals/{id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokeWithdrawOutcome {
    /// Proposal state after the call (`"rejected"` or `"accepted"`).
    pub state: String,
    /// `true` when this call transitioned a `pending` proposal to `rejected`.
    pub withdrawn: bool,
    /// Resulting hub memory ID when the proposal had already been accepted.
    pub memory_id: Option<String>,
}

/// Effective caller scope reported by `GET /v1/sync/memories` for spoke-side
/// scope-revocation pruning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMemorySyncScopeSummary {
    pub include_personal_memory: bool,
    pub accessible_vaults: Vec<String>,
}

/// One page returned by `GET /v1/sync/documents`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteManifestPage {
    pub hub_instance_id: String,
    pub items: Vec<RemoteManifestDoc>,
    pub next_cursor: Option<String>,
    pub watermark: Option<String>,
}

/// One page returned by `GET /v1/sync/memories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMemorySyncPage {
    pub hub_instance_id: String,
    pub items: Vec<RemoteMemorySyncEntry>,
    pub next_cursor: Option<String>,
    pub watermark: Option<String>,
    pub scope_summary: RemoteMemorySyncScopeSummary,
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
    /// Client with per-chunk `read_timeout` for metadata calls and `GET` blob downloads.
    http: Client,
    /// Client without `read_timeout` strictly for streaming `PUT` blob uploads
    /// guarded by an explicit chunk-progress stall watchdog.
    upload_http: Client,
    upload_idle_timeout: Duration,
}

impl SpokeHttpClient {
    /// Validates `hub_url`, refusing plain `http://` to non-loopback hosts
    /// unless `allow_insecure_http` is explicitly enabled.
    pub fn validate_hub_url(hub_url: &Url, allow_insecure_http: bool) -> Result<(), SpokeError> {
        match hub_url.scheme() {
            "https" => {}
            "http" => {
                let host = hub_url.host_str().unwrap_or_default();
                if !allow_insecure_http && !is_loopback_host(host) {
                    return Err(SpokeError::InvalidUrl(format!(
                        "refusing to send bearer token over insecure http:// to non-loopback host '{host}'; use https:// or pass --allow-insecure-http"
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
        Ok(())
    }

    /// Constructs a spoke client pointing at `hub_url` using `bearer_token`.
    ///
    /// Refuses sending bearer tokens over plain `http://` to non-loopback hosts.
    pub fn new(hub_url: Url, bearer_token: Zeroizing<String>) -> Result<Self, SpokeError> {
        Self::new_with_options(hub_url, bearer_token, false)
    }

    /// Constructs a spoke client explicitly opting in to plain `http://` for
    /// non-loopback hosts (e.g., trusted private LAN / test proxy).
    pub fn new_allowing_insecure_http(
        hub_url: Url,
        bearer_token: Zeroizing<String>,
    ) -> Result<Self, SpokeError> {
        Self::new_with_options(hub_url, bearer_token, true)
    }

    /// Constructs a spoke client with explicit `allow_insecure_http` control.
    pub fn new_with_options(
        hub_url: Url,
        bearer_token: Zeroizing<String>,
        allow_insecure_http: bool,
    ) -> Result<Self, SpokeError> {
        Self::validate_hub_url(&hub_url, allow_insecure_http)?;
        if bearer_token.trim().is_empty() {
            return Err(SpokeError::InvalidToken);
        }
        // Validate header value up front without logging the token.
        let _ = build_auth_header(&bearer_token)?;

        let http = Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(IDLE_STREAM_TIMEOUT)
            .build()
            .map_err(|err| SpokeError::Transport(err.to_string()))?;

        let upload_http = Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|err| SpokeError::Transport(err.to_string()))?;

        Ok(Self {
            base_url: hub_url,
            token: bearer_token,
            http,
            upload_http,
            upload_idle_timeout: IDLE_STREAM_TIMEOUT,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_upload_idle_timeout(mut self, timeout: Duration) -> Self {
        self.upload_idle_timeout = timeout;
        self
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
            .header(auth_header_name(), auth)
            .timeout(METADATA_REQUEST_TIMEOUT)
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
        let started = Instant::now();
        let last_progress_ms = Arc::new(AtomicU64::new(0));
        let stream_progress = Arc::clone(&last_progress_ms);
        let stream = try_unfold(
            (file, stream_progress),
            move |(mut file, progress)| async move {
                let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
                let read_len = file.read(&mut buf).await?;
                let now_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                progress.store(now_ms, Ordering::Release);
                if read_len == 0 {
                    Ok::<Option<(Vec<u8>, (tokio::fs::File, Arc<AtomicU64>))>, std::io::Error>(None)
                } else {
                    buf.truncate(read_len);
                    Ok(Some((buf, (file, progress))))
                }
            },
        );
        let body = reqwest::Body::wrap_stream(stream);
        let idle_timeout = self.upload_idle_timeout;
        let watchdog_progress = Arc::clone(&last_progress_ms);
        let watchdog = async move {
            loop {
                let last_ms = watchdog_progress.load(Ordering::Acquire);
                let now_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let elapsed = Duration::from_millis(now_ms.saturating_sub(last_ms));
                if elapsed >= idle_timeout {
                    return;
                }
                tokio::time::sleep(idle_timeout.saturating_sub(elapsed)).await;
            }
        };

        let send_fut = self
            .upload_http
            .put(url)
            .header(auth_header_name(), auth)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(reqwest::header::CONTENT_LENGTH, metadata.len())
            .body(body)
            .send();

        let resp = tokio::select! {
            result = send_fut => {
                result.map_err(|err| SpokeError::Transport(err.without_url().to_string()))?
            }
            () = watchdog => {
                return Err(SpokeError::Transport(format!(
                    "blob upload stalled (no progress for {}ms)",
                    idle_timeout.as_millis()
                )));
            }
        };

        match resp.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(()),
            StatusCode::UNAUTHORIZED => Err(SpokeError::Unauthorized),
            StatusCode::FORBIDDEN => {
                // `upload_http` has no `read_timeout`, so bound reading error
                // response bodies explicitly with `METADATA_REQUEST_TIMEOUT`.
                let body = tokio::time::timeout(
                    METADATA_REQUEST_TIMEOUT,
                    read_bounded_text(resp, MAX_RESPONSE_BYTES),
                )
                .await
                .unwrap_or_else(|_| "<error body timed out>".to_owned());
                Err(SpokeError::Forbidden(body))
            }
            status => {
                let body = tokio::time::timeout(
                    METADATA_REQUEST_TIMEOUT,
                    read_bounded_text(resp, MAX_RESPONSE_BYTES),
                )
                .await
                .unwrap_or_else(|_| "<error body timed out>".to_owned());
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
            .header(auth_header_name(), auth)
            .header(CONTENT_TYPE, "application/json")
            .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION)
            .timeout(METADATA_REQUEST_TIMEOUT)
            .json(&payload)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        let resp = ensure_ok_response(resp, false).await?;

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
            args.insert("evidence".to_owned(), encode_evidence(&req.evidence));
        }

        let structured = self.call_mcp_tool("remember", args).await?;
        parse_proposal_outcome("remember", &structured)
    }

    /// Invokes the hub's `revise` MCP tool with a deterministic `operation_id`.
    pub async fn revise(&self, req: &ReviseRequest) -> Result<SpokeRememberOutcome, SpokeError> {
        let mut args = serde_json::Map::new();
        args.insert(
            "operationId".to_owned(),
            Value::String(req.operation_id.as_str().to_owned()),
        );
        args.insert(
            "memoryId".to_owned(),
            Value::String(req.target_memory_id.as_str().to_owned()),
        );
        match &req.action {
            RevisionAction::Correct { statement } => {
                args.insert("action".to_owned(), Value::String("correct".to_owned()));
                args.insert("statement".to_owned(), Value::String(statement.clone()));
            }
            RevisionAction::Forget => {
                args.insert("action".to_owned(), Value::String("forget".to_owned()));
            }
            RevisionAction::Verify => {
                args.insert("action".to_owned(), Value::String("verify".to_owned()));
            }
        }
        if let Some(ref reason) = req.reason {
            args.insert("reason".to_owned(), Value::String(reason.clone()));
        }
        if !req.evidence.is_empty() {
            args.insert("evidence".to_owned(), encode_evidence(&req.evidence));
        }

        let structured = self.call_mcp_tool("revise", args).await?;
        parse_proposal_outcome("revise", &structured)
    }

    /// Withdraws a caller-owned pending proposal (`DELETE /v1/proposals/{id}`),
    /// returning its post-call state (and `memory_id` if already accepted).
    pub async fn withdraw_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<SpokeWithdrawOutcome, SpokeError> {
        let url = self.endpoint(&format!("/v1/proposals/{proposal_id}"))?;
        let auth = build_auth_header(&self.token)?;
        let resp = self
            .http
            .delete(url)
            .header(auth_header_name(), auth)
            .timeout(METADATA_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        let resp = ensure_ok_response(resp, true).await?;

        let raw_bytes = read_bounded_bytes(resp, MAX_RESPONSE_BYTES).await?;
        let payload: Value = serde_json::from_slice(&raw_bytes).map_err(|err| {
            SpokeError::Protocol(format!("invalid proposal withdraw JSON: {err}"))
        })?;
        let state = payload
            .get("state")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| SpokeError::Protocol("withdraw response missing state".into()))?
            .to_owned();
        let withdrawn = payload
            .get("withdrawn")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let memory_id = payload
            .get("memoryId")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        Ok(SpokeWithdrawOutcome {
            state,
            withdrawn,
            memory_id,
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
    async fn get_sync_page_payload(
        &self,
        path: &str,
        label: &str,
        cursor: Option<&str>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<Value, SpokeError> {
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
            .header(auth_header_name(), auth)
            .timeout(METADATA_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        let resp = ensure_ok_response(resp, false).await?;

        let raw_bytes = read_bounded_bytes(resp, max_bytes).await?;
        serde_json::from_slice(&raw_bytes)
            .map_err(|err| SpokeError::Protocol(format!("invalid {label} JSON: {err}")))
    }

    /// Fetches one keyset-paginated document manifest page (`GET /v1/sync/documents`).
    pub async fn fetch_manifest_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<RemoteManifestPage, SpokeError> {
        let payload = self
            .get_sync_page_payload(
                "/v1/sync/documents",
                "manifest",
                cursor,
                limit,
                MAX_MANIFEST_RESPONSE_BYTES,
            )
            .await?;
        let envelope = extract_envelope_fields(&payload, "manifest")?;
        let mut items = Vec::with_capacity(envelope.items.len());
        for entry in envelope.items {
            items.push(parse_manifest_doc(entry, &envelope.hub_instance_id)?);
        }
        Ok(RemoteManifestPage {
            hub_instance_id: envelope.hub_instance_id,
            items,
            next_cursor: envelope.next_cursor,
            watermark: envelope.watermark,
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
        let resp = self
            .http
            .get(url)
            .header(auth_header_name(), auth)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;

        let mut resp = ensure_ok_response(resp, false).await?;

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
        let payload = self
            .get_sync_page_payload(
                "/v1/sync/memories",
                "memory sync",
                cursor,
                limit,
                MAX_MEMORY_SYNC_RESPONSE_BYTES,
            )
            .await?;
        let envelope = extract_envelope_fields(&payload, "memory sync")?;
        let scope_summary = parse_scope_summary(&payload)?;
        let mut items = Vec::with_capacity(envelope.items.len());
        for entry in envelope.items {
            items.push(parse_remote_memory_sync_entry(entry)?);
        }
        Ok(RemoteMemorySyncPage {
            hub_instance_id: envelope.hub_instance_id,
            items,
            next_cursor: envelope.next_cursor,
            watermark: envelope.watermark,
            scope_summary,
        })
    }
}

async fn ensure_ok_response(
    resp: reqwest::Response,
    parse_domain_not_found: bool,
) -> Result<reqwest::Response, SpokeError> {
    match resp.status() {
        StatusCode::OK => Ok(resp),
        StatusCode::UNAUTHORIZED => Err(SpokeError::Unauthorized),
        StatusCode::FORBIDDEN => {
            let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
            Err(SpokeError::Forbidden(body))
        }
        StatusCode::NOT_FOUND if parse_domain_not_found => {
            let body = read_bounded_text(resp, MAX_RESPONSE_BYTES).await;
            // Only treat 404 as a domain `NotFound` when the hub returned its
            // structured `{"code":"not_found"}` payload. Plain 404s from an
            // older hub lacking `/v1/proposals/{id}` remain `HttpStatus { 404 }`.
            if let Ok(val) = serde_json::from_str::<Value>(&body) {
                if val.get("code").and_then(Value::as_str) == Some("not_found") {
                    let msg = val
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("resource not found")
                        .to_owned();
                    return Err(SpokeError::NotFound(msg));
                }
            }
            Err(SpokeError::HttpStatus { status: 404, body })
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

struct SyncEnvelope<'a> {
    hub_instance_id: String,
    items: &'a [Value],
    next_cursor: Option<String>,
    watermark: Option<String>,
}

fn extract_envelope_fields<'a>(
    payload: &'a Value,
    label: &str,
) -> Result<SyncEnvelope<'a>, SpokeError> {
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
    let watermark = payload
        .get("watermark")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let items = payload
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| SpokeError::Protocol(format!("{label} missing items array")))?;
    Ok(SyncEnvelope {
        hub_instance_id,
        items,
        next_cursor,
        watermark,
    })
}

fn encode_evidence(evidence: &[lattice_hub::domain::EvidenceRef]) -> Value {
    let items: Vec<Value> = evidence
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
    Value::Array(items)
}
