//! Streaming staged-blob HTTP routes (`GET|HEAD|PUT /v1/blobs/{sha256}`).
//!
//! Uses incremental `AsyncRead` streaming directly from `axum::body::Body` on
//! uploads and chunked `futures::stream::try_unfold` streaming on downloads,
//! with zero full-body RAM buffering and no 1 MiB JSON-RPC body limit.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Extension, Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{stream, Stream};
use lattice_hub::domain::{BlobPresence, ContentDigest, HubError, Principal};
use lattice_hub::ports::{BlobStream, BLOB_STREAM_BUFFER_BYTES};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use crate::protocol::AppState;

/// Adapts an [`axum::body::Body`] into a streaming [`AsyncRead`] without buffering
/// the entire payload in memory.
struct BodyAsyncRead {
    stream: BodyDataStream,
    current: Bytes,
}

impl BodyAsyncRead {
    fn new(body: Body) -> Self {
        Self {
            stream: body.into_data_stream(),
            current: Bytes::new(),
        }
    }
}

impl AsyncRead for BodyAsyncRead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }

        while self.current.is_empty() {
            match Pin::new(&mut self.stream).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if !chunk.is_empty() {
                        self.current = chunk;
                    }
                }
                Poll::Ready(Some(Err(err))) => {
                    return Poll::Ready(Err(io::Error::other(err)));
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }

        let to_copy = self.current.len().min(buf.remaining());
        if let Some(slice) = self.current.get(..to_copy) {
            buf.put_slice(slice);
        }
        let _ = self.current.split_to(to_copy);
        Poll::Ready(Ok(()))
    }
}

/// Handles `HEAD /v1/blobs/{sha256}` (visibility-scoped blob presence check).
///
/// Returns `200 OK` with `Content-Length` if the blob is staged by this client or
/// already referenced inside its `write_vaults`, `404 Not Found` otherwise, and
/// `501 Not Implemented` when the hub is deployed read-only without blob staging.
pub(crate) async fn handle_blob_head(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(raw_sha256): Path<String>,
) -> Response {
    let sha256 = match parse_digest(&raw_sha256) {
        Ok(digest) => digest,
        Err(message) => return invalid_digest_response(message),
    };

    match state.hub.check_blob(&principal, sha256).await {
        Ok(BlobPresence::Present { size_bytes }) => {
            let mut resp = StatusCode::OK.into_response();
            if let Ok(len_value) = HeaderValue::from_str(&size_bytes.to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, len_value);
            }
            resp
        }
        Ok(BlobPresence::Missing) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => hub_error_response(&err, true),
    }
}

/// Handles `GET /v1/blobs/{sha256}` (streaming read-only blob download).
///
/// Enforces `Capability::Sync` and scope via `Hub::open_blob` (returning `404`
/// for missing or out-of-scope digests so no cross-vault existence oracle leaks).
pub(crate) async fn handle_blob_get(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(raw_sha256): Path<String>,
) -> Response {
    let sha256 = match parse_digest(&raw_sha256) {
        Ok(digest) => digest,
        Err(message) => return invalid_digest_response(message),
    };

    match state.hub.open_blob(&principal, sha256).await {
        Ok(download) => {
            let content_type = sanitize_content_type(download.mime_type.as_deref());
            let idle_timeout = state.hub.settings().upload_timeout;
            let mut resp = Response::new(Body::from_stream(blob_read_stream(
                download.stream,
                idle_timeout,
            )));
            *resp.status_mut() = StatusCode::OK;
            let headers = resp.headers_mut();
            headers.insert(header::CONTENT_TYPE, content_type);
            if let Ok(len_value) = HeaderValue::from_str(&download.size_bytes.to_string()) {
                headers.insert(header::CONTENT_LENGTH, len_value);
            }
            headers.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment"),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            resp
        }
        Err(err) => hub_error_response(&err, false),
    }
}

/// Streams `stream` in reusable [`BLOB_STREAM_BUFFER_BYTES`] chunks while
/// enforcing `chunk_timeout` as a per-chunk idle deadline (slowloris /
/// stalled-client and stalled-I/O file descriptor protection).
fn blob_read_stream(
    stream: BlobStream,
    chunk_timeout: Duration,
) -> impl Stream<Item = io::Result<Bytes>> + Send {
    let initial = (
        stream,
        vec![0u8; BLOB_STREAM_BUFFER_BYTES],
        tokio::time::Instant::now(),
    );
    stream::try_unfold(
        initial,
        move |(mut reader, mut buf, last_progress)| async move {
            let elapsed = last_progress.elapsed();
            if elapsed >= chunk_timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "blob download stream idle timeout exceeded",
                ));
            }
            let remaining = chunk_timeout.saturating_sub(elapsed);
            let n = match tokio::time::timeout(remaining, reader.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                Ok(Err(err)) => return Err(err),
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "blob download chunk read timed out",
                    ));
                }
            };
            if n == 0 {
                return Ok(None);
            }
            let Some(slice) = buf.get(..n) else {
                return Err(io::Error::other("blob read exceeded buffer capacity"));
            };
            let chunk = Bytes::copy_from_slice(slice);
            Ok(Some((chunk, (reader, buf, tokio::time::Instant::now()))))
        },
    )
}

fn sanitize_content_type(raw: Option<&str>) -> HeaderValue {
    let fallback = || HeaderValue::from_static("application/octet-stream");
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback();
    };
    if value.bytes().any(|b| b.is_ascii_control()) {
        return fallback();
    }
    let essence = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if is_active_content_mime(&essence) {
        return fallback();
    }
    HeaderValue::from_str(value).unwrap_or_else(|_| fallback())
}

/// Returns `true` for MIME types browsers may execute or render as active web
/// content (HTML, SVG, XML, JS); downloaded blobs with these types are served
/// as `application/octet-stream` alongside `Content-Disposition: attachment`
/// and `X-Content-Type-Options: nosniff`.
fn is_active_content_mime(essence: &str) -> bool {
    matches!(
        essence,
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "text/xml"
            | "application/xml"
            | "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
    ) || essence.ends_with("+xml")
        || essence.ends_with("+html")
}

/// Handles `PUT /v1/blobs/{sha256}` (streaming staged blob upload).
///
/// Returns `201 Created` for a newly staged blob, `200 OK` when an identical
/// staged blob already existed, and `501 Not Implemented` when the hub is
/// deployed read-only without blob staging.
pub(crate) async fn handle_blob_put(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(raw_sha256): Path<String>,
    body: Body,
) -> Response {
    let sha256 = match parse_digest(&raw_sha256) {
        Ok(digest) => digest,
        Err(message) => return invalid_digest_response(message),
    };

    let stream: BlobStream = Box::new(BodyAsyncRead::new(body));
    match state.hub.stage_blob(&principal, sha256, stream).await {
        Ok(staged) => {
            let status = if staged.already_staged {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            (
                status,
                Json(json!({
                    "sha256": staged.sha256.to_hex(),
                    "sizeBytes": staged.size_bytes,
                    "alreadyStaged": staged.already_staged,
                })),
            )
                .into_response()
        }
        Err(err) => hub_error_response(&err, false),
    }
}

fn parse_digest(raw: &str) -> Result<ContentDigest, String> {
    ContentDigest::from_hex(raw).map_err(|err| err.to_string())
}

fn invalid_digest_response(message: String) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "code": "invalid_digest",
            "message": message,
        })),
    )
        .into_response()
}

pub(crate) fn hub_error_response(err: &HubError, empty_body: bool) -> Response {
    let status = match err {
        HubError::Denied(_) => StatusCode::FORBIDDEN,
        HubError::DigestMismatch | HubError::InvalidQuery(_) | HubError::InvalidCursor => {
            StatusCode::BAD_REQUEST
        }
        HubError::BlobNotFound | HubError::NotFound => StatusCode::NOT_FOUND,
        HubError::PayloadTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
        HubError::QuotaExceeded => StatusCode::INSUFFICIENT_STORAGE,
        HubError::FeatureDisabled => StatusCode::NOT_IMPLEMENTED,
        HubError::TimedOut => StatusCode::GATEWAY_TIMEOUT,
        HubError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };

    if empty_body {
        return status.into_response();
    }

    let payload = match err {
        HubError::PayloadTooLarge { max_bytes } => json!({
            "code": err.code().as_str(),
            "message": err.to_string(),
            "maxBytes": max_bytes,
        }),
        HubError::Internal(_) => json!({
            "code": err.code().as_str(),
            "message": "internal hub error",
        }),
        other => json!({
            "code": other.code().as_str(),
            "message": other.to_string(),
        }),
    };

    (status, Json(payload)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    struct PendingReader;

    impl AsyncRead for PendingReader {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    #[test]
    fn sanitize_content_type_neutralizes_active_web_mimes() {
        for active in [
            "text/html",
            "text/html; charset=utf-8",
            "TEXT/HTML",
            "image/svg+xml",
            "application/xhtml+xml",
            "application/javascript",
            "text/javascript",
            "application/xml",
            "application/rss+xml",
        ] {
            assert_eq!(
                sanitize_content_type(Some(active)).to_str().ok(),
                Some("application/octet-stream"),
                "expected active MIME `{active}` to downgrade"
            );
        }
        assert_eq!(
            sanitize_content_type(Some("application/pdf")).to_str().ok(),
            Some("application/pdf")
        );
        assert_eq!(
            sanitize_content_type(Some("text/plain; charset=utf-8"))
                .to_str()
                .ok(),
            Some("text/plain; charset=utf-8")
        );
    }

    #[tokio::test]
    async fn blob_read_stream_times_out_when_reader_stalls() {
        let mut s = Box::pin(blob_read_stream(
            Box::new(PendingReader),
            Duration::from_millis(25),
        ));
        let item = s.next().await;
        match item {
            Some(Err(err)) => assert_eq!(err.kind(), io::ErrorKind::TimedOut),
            other => assert!(
                matches!(other, Some(Err(_))),
                "expected TimedOut error from stalled reader"
            ),
        }
    }
}
