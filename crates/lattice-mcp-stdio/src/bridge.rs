//! Stateless Streamable HTTP forwarding bridge.

use std::io;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{redirect, Client};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};
use url::Url;
use zeroize::Zeroizing;

use crate::framing::{
    compact_json_line, extract_negotiated_protocol_version, extract_request_id,
    is_initialize_request, jsonrpc_error_line, read_bounded_line, FrameError,
    MAX_STDIN_FRAME_BYTES,
};
use crate::token::BearerToken;

/// Header name defined by MCP Streamable HTTP (`2025-03-26` / `2025-06-18`).
pub const MCP_PROTOCOL_VERSION_HEADER: &str = "MCP-Protocol-Version";

/// Connect timeout for HTTP requests to the hub.
///
/// Protocol/UX bound: fails fast on unreachable hosts or dead tunnels while
/// allowing normal TLS/TCP handshake jitter over WAN or Tailscale links.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Per-request timeout for HTTP requests to the hub.
///
/// Protocol/UX bound: long enough for local embedding and cross-encoder reranking,
/// short enough that a wedged upstream does not hang stdio clients indefinitely.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum HTTP response body accepted from the hub (8 MiB).
///
/// Memory-safety bound: protects the stdio bridge against unbounded allocations
/// from a misbehaving server or reverse proxy.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_SERVER_ERROR: i64 = -32000;
const JSONRPC_UNAUTHORIZED: i64 = -32001;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("failed to construct authorization header")]
    InvalidHeader,
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("HTTP response exceeded maximum size of {MAX_HTTP_RESPONSE_BYTES} bytes")]
    ResponseTooLarge,
}

#[async_trait]
pub trait HttpPostTransport: Send + Sync {
    async fn post(
        &self,
        url: &Url,
        bearer: &BearerToken,
        protocol_version: Option<&str>,
        body: String,
    ) -> Result<HttpReply, TransportError>;
}

pub struct ReqwestTransport {
    client: Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, reqwest::Error> {
        // Never follow redirects so the bearer token cannot leak to another host.
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(redirect::Policy::none())
            .build()?;
        Ok(Self { client })
    }
}

#[async_trait]
impl HttpPostTransport for ReqwestTransport {
    async fn post(
        &self,
        url: &Url,
        bearer: &BearerToken,
        protocol_version: Option<&str>,
        body: String,
    ) -> Result<HttpReply, TransportError> {
        let raw_auth = Zeroizing::new(format!("Bearer {}", bearer.as_str()));
        let mut auth_value =
            HeaderValue::from_str(&raw_auth).map_err(|_| TransportError::InvalidHeader)?;
        auth_value.set_sensitive(true);

        let mut request = self
            .client
            .post(url.clone())
            .header(AUTHORIZATION, auth_value)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .header(ACCEPT, HeaderValue::from_static("application/json"))
            .body(body);

        if let Some(version) = protocol_version {
            let header_value =
                HeaderValue::from_str(version).map_err(|_| TransportError::InvalidHeader)?;
            request = request.header(MCP_PROTOCOL_VERSION_HEADER, header_value);
        }

        let mut response = request
            .send()
            .await
            .map_err(|err| TransportError::Http(err.without_url().to_string()))?;

        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| TransportError::Http(err.without_url().to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
                return Err(TransportError::ResponseTooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }

        Ok(HttpReply {
            status,
            body: bytes,
        })
    }
}

/// Runs the stdio JSON-RPC bridge against any `HttpPostTransport`.
pub struct Bridge<T> {
    url: Url,
    bearer: BearerToken,
    transport: T,
    protocol_version: Option<String>,
}

impl<T: HttpPostTransport> Bridge<T> {
    pub fn new(url: Url, bearer: BearerToken, transport: T) -> Self {
        Self {
            url,
            bearer,
            transport,
            protocol_version: None,
        }
    }

    pub async fn run<R, W>(&mut self, reader: &mut R, writer: &mut W) -> io::Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        loop {
            let line = match read_bounded_line(reader, MAX_STDIN_FRAME_BYTES).await {
                Ok(Some(line)) => line,
                Ok(None) => return Ok(()),
                Err(FrameError::TooLarge { max_bytes }) => {
                    eprintln!(
                        "lattice-mcp-stdio: dropped oversized stdin frame (>{max_bytes} bytes)"
                    );
                    write_line(
                        writer,
                        &jsonrpc_error_line(
                            None,
                            JSONRPC_INVALID_REQUEST,
                            "request frame exceeded maximum stdio size",
                        ),
                    )
                    .await?;
                    continue;
                }
                Err(FrameError::InvalidUtf8(err)) => {
                    eprintln!("lattice-mcp-stdio: dropped non-UTF-8 stdin frame: {err}");
                    write_line(
                        writer,
                        &jsonrpc_error_line(None, JSONRPC_PARSE_ERROR, "invalid UTF-8 input"),
                    )
                    .await?;
                    continue;
                }
                Err(FrameError::Io(err)) => return Err(err),
            };

            if line.trim().is_empty() {
                continue;
            }

            let parsed: Value = match serde_json::from_str(&line) {
                Ok(value) => value,
                Err(err) => {
                    eprintln!("lattice-mcp-stdio: invalid JSON-RPC input: {err}");
                    write_line(
                        writer,
                        &jsonrpc_error_line(None, JSONRPC_PARSE_ERROR, "malformed JSON-RPC input"),
                    )
                    .await?;
                    continue;
                }
            };

            let id = extract_request_id(&parsed);
            let is_init = is_initialize_request(&parsed);

            match self
                .transport
                .post(
                    &self.url,
                    &self.bearer,
                    self.protocol_version.as_deref(),
                    line,
                )
                .await
            {
                Ok(reply) => {
                    self.handle_reply(reply, id, is_init, writer).await?;
                }
                Err(err) => {
                    eprintln!("lattice-mcp-stdio: transport error: {err}");
                    if id.is_some() {
                        write_line(
                            writer,
                            &jsonrpc_error_line(
                                id,
                                JSONRPC_SERVER_ERROR,
                                &format!("failed to reach Lattice hub: {err}"),
                            ),
                        )
                        .await?;
                    }
                }
            }
        }
    }

    async fn handle_reply<W>(
        &mut self,
        reply: HttpReply,
        id: Option<Value>,
        is_init: bool,
        writer: &mut W,
    ) -> io::Result<()>
    where
        W: AsyncWrite + Unpin,
    {
        match reply.status {
            202 => Ok(()),
            200 => {
                if reply.body.iter().all(u8::is_ascii_whitespace) {
                    if id.is_some() {
                        eprintln!(
                            "lattice-mcp-stdio: hub returned empty HTTP 200 body for request"
                        );
                        write_line(
                            writer,
                            &jsonrpc_error_line(
                                id,
                                JSONRPC_SERVER_ERROR,
                                "Lattice hub returned empty HTTP 200 response",
                            ),
                        )
                        .await?;
                    }
                    return Ok(());
                }
                match compact_json_line(&reply.body) {
                    Ok(line) => {
                        if is_init {
                            if let Some(version) = extract_negotiated_protocol_version(&reply.body)
                            {
                                self.protocol_version = Some(version);
                            }
                        }
                        write_line(writer, &line).await
                    }
                    Err(err) => {
                        eprintln!("lattice-mcp-stdio: hub returned invalid JSON: {err}");
                        if id.is_some() {
                            write_line(
                                writer,
                                &jsonrpc_error_line(
                                    id,
                                    JSONRPC_SERVER_ERROR,
                                    "Lattice hub returned invalid JSON",
                                ),
                            )
                            .await?;
                        }
                        Ok(())
                    }
                }
            }
            401 => {
                eprintln!("lattice-mcp-stdio: hub rejected bearer token (HTTP 401)");
                if id.is_some() {
                    write_line(
                        writer,
                        &jsonrpc_error_line(
                            id,
                            JSONRPC_UNAUTHORIZED,
                            "unauthorized: bearer token was rejected by the Lattice hub",
                        ),
                    )
                    .await?;
                }
                Ok(())
            }
            403 => {
                eprintln!("lattice-mcp-stdio: hub rejected request origin/host (HTTP 403)");
                if id.is_some() {
                    write_line(
                        writer,
                        &jsonrpc_error_line(
                            id,
                            JSONRPC_SERVER_ERROR,
                            "forbidden: request rejected by hub origin/host policy (HTTP 403)",
                        ),
                    )
                    .await?;
                }
                Ok(())
            }
            status => {
                eprintln!("lattice-mcp-stdio: hub returned unexpected HTTP {status}");
                if id.is_some() {
                    write_line(
                        writer,
                        &jsonrpc_error_line(
                            id,
                            JSONRPC_SERVER_ERROR,
                            &format!("Lattice hub returned HTTP {status}"),
                        ),
                    )
                    .await?;
                }
                Ok(())
            }
        }
    }
}

async fn write_line<W: AsyncWrite + Unpin>(writer: &mut W, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use tokio::io::BufReader;

    use super::*;

    #[derive(Clone)]
    struct RecordedCall {
        protocol_version: Option<String>,
    }

    struct FakeTransport {
        replies: Mutex<VecDeque<Result<HttpReply, TransportError>>>,
        calls: Arc<Mutex<Vec<RecordedCall>>>,
    }

    #[async_trait]
    impl HttpPostTransport for FakeTransport {
        async fn post(
            &self,
            _url: &Url,
            _bearer: &BearerToken,
            protocol_version: Option<&str>,
            _body: String,
        ) -> Result<HttpReply, TransportError> {
            if let Ok(mut calls) = self.calls.lock() {
                calls.push(RecordedCall {
                    protocol_version: protocol_version.map(ToOwned::to_owned),
                });
            }
            self.replies
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front())
                .unwrap_or(Err(TransportError::Http("no mock reply".to_owned())))
        }
    }

    #[tokio::test]
    async fn forwards_protocol_version_and_skips_202_notifications() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = FakeTransport {
            replies: Mutex::new(VecDeque::from([
                Ok(HttpReply {
                    status: 200,
                    body: br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#
                        .to_vec(),
                }),
                Ok(HttpReply {
                    status: 202,
                    body: Vec::new(),
                }),
                Ok(HttpReply {
                    status: 200,
                    body: b"{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 2,\n  \"result\": {}\n}".to_vec(),
                }),
            ])),
            calls: Arc::clone(&calls),
        };

        let Ok(url) = Url::parse("http://127.0.0.1:7420/mcp") else {
            return;
        };
        let Ok(token) = BearerToken::new("tok-abc".to_owned()) else {
            return;
        };
        let mut bridge = Bridge::new(url, token, transport);

        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n"
        );
        let mut reader = BufReader::new(input.as_bytes());
        let mut out = Vec::new();
        assert!(bridge.run(&mut reader, &mut out).await.is_ok());

        let out_str = String::from_utf8(out).unwrap_or_default();
        let lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines.first().copied(),
            Some(r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#)
        );
        assert_eq!(
            lines.get(1).copied(),
            Some(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#)
        );

        let recorded = calls.lock().ok().map(|c| c.clone()).unwrap_or_default();
        assert_eq!(recorded.len(), 3);
        assert_eq!(
            recorded.first().and_then(|c| c.protocol_version.as_deref()),
            None
        );
        assert_eq!(
            recorded.get(1).and_then(|c| c.protocol_version.as_deref()),
            Some("2025-06-18")
        );
        assert_eq!(
            recorded.get(2).and_then(|c| c.protocol_version.as_deref()),
            Some("2025-06-18")
        );
    }

    #[tokio::test]
    async fn wraps_401_and_transport_errors_for_requests_only() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = FakeTransport {
            replies: Mutex::new(VecDeque::from([
                Ok(HttpReply {
                    status: 401,
                    body: br#"{"error":"unauthorized"}"#.to_vec(),
                }),
                Err(TransportError::Http("connection refused".to_owned())),
                Ok(HttpReply {
                    status: 503,
                    body: Vec::new(),
                }),
            ])),
            calls,
        };

        let Ok(url) = Url::parse("http://127.0.0.1:7420/mcp") else {
            return;
        };
        let Ok(token) = BearerToken::new("tok-abc".to_owned()) else {
            return;
        };
        let mut bridge = Bridge::new(url, token, transport);

        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\"}\n"
        );
        let mut reader = BufReader::new(input.as_bytes());
        let mut out = Vec::new();
        assert!(bridge.run(&mut reader, &mut out).await.is_ok());

        let out_str = String::from_utf8(out).unwrap_or_default();
        let lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(lines.len(), 2);

        let first: Option<Value> = lines.first().and_then(|l| serde_json::from_str(l).ok());
        assert_eq!(
            first.as_ref().and_then(|v| v.get("id")),
            Some(&Value::from(10))
        );
        assert_eq!(
            first
                .as_ref()
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("code")),
            Some(&Value::from(JSONRPC_UNAUTHORIZED))
        );

        let second: Option<Value> = lines.get(1).and_then(|l| serde_json::from_str(l).ok());
        assert_eq!(
            second.as_ref().and_then(|v| v.get("id")),
            Some(&Value::from(11))
        );
        assert_eq!(
            second
                .as_ref()
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("code")),
            Some(&Value::from(JSONRPC_SERVER_ERROR))
        );
    }

    #[tokio::test]
    async fn emits_parse_error_on_malformed_json_without_calling_hub() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = FakeTransport {
            replies: Mutex::new(VecDeque::new()),
            calls: Arc::clone(&calls),
        };

        let Ok(url) = Url::parse("http://127.0.0.1:7420/mcp") else {
            return;
        };
        let Ok(token) = BearerToken::new("tok-abc".to_owned()) else {
            return;
        };
        let mut bridge = Bridge::new(url, token, transport);

        let mut reader = BufReader::new(b"{not-json\n".as_slice());
        let mut out = Vec::new();
        assert!(bridge.run(&mut reader, &mut out).await.is_ok());

        let recorded_len = calls.lock().ok().map(|c| c.len()).unwrap_or(1);
        assert_eq!(recorded_len, 0);

        let out_str = String::from_utf8(out).unwrap_or_default();
        let val: Option<Value> = serde_json::from_str(out_str.trim()).ok();
        assert_eq!(
            val.as_ref()
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("code")),
            Some(&Value::from(JSONRPC_PARSE_ERROR))
        );
    }

    #[tokio::test]
    async fn empty_200_body_for_request_emits_server_error() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let transport = FakeTransport {
            replies: Mutex::new(VecDeque::from([Ok(HttpReply {
                status: 200,
                body: b"   ".to_vec(),
            })])),
            calls,
        };

        let Ok(url) = Url::parse("http://127.0.0.1:7420/mcp") else {
            return;
        };
        let Ok(token) = BearerToken::new("tok-abc".to_owned()) else {
            return;
        };
        let mut bridge = Bridge::new(url, token, transport);

        let mut reader = BufReader::new(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#.as_slice());
        let mut out = Vec::new();
        assert!(bridge.run(&mut reader, &mut out).await.is_ok());

        let out_str = String::from_utf8(out).unwrap_or_default();
        let val: Option<Value> = serde_json::from_str(out_str.trim()).ok();
        assert_eq!(
            val.as_ref().and_then(|v| v.get("id")),
            Some(&Value::from(7))
        );
        assert_eq!(
            val.as_ref()
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("code")),
            Some(&Value::from(JSONRPC_SERVER_ERROR))
        );
    }
}
