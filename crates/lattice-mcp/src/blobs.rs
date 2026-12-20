//! Streaming staged-blob HTTP routes (`GET|HEAD|PUT /v1/blobs/{sha256}`).
//!
//! Uses incremental `AsyncRead` streaming directly from `axum::body::Body` on
//! uploads and chunked `futures::stream::try_unfold` streaming on downloads,
//! with zero full-body RAM buffering and no 1 MiB JSON-RPC body limit.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{stream, Stream};
use lattice_hub::domain::{BlobPresence, ContentDigest, HubError, BLOB_STREAM_BUFFER_BYTES};
use lattice_hub::ports::BlobStream;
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
    Path(raw_sha256): Path<String>,
    headers: HeaderMap,
) -> Response {
    let principal = match state.auth.principal(&headers).await {
        Ok(principal) => principal,
        Err(err) => return err.into_response(),
    };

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
/// Enforces read capability and scope via `Hub::open_blob` (returning `404` for
/// missing or out-of-scope digests so no cross-vault existence oracle leaks).
pub(crate) async fn handle_blob_get(
    State(state): State<AppState>,
    Path(raw_sha256): Path<String>,
    headers: HeaderMap,
) -> Response {
    let principal = match state.auth.principal(&headers).await {
        Ok(principal) => principal,
        Err(err) => return err.into_response(),
    };

    let sha256 = match parse_digest(&raw_sha256) {
        Ok(digest) => digest,
        Err(message) => return invalid_digest_response(message),
    };

    match state.hub.open_blob(&principal, sha256).await {
        Ok(download) => {
            let content_type = sanitize_content_type(download.mime_type.as_deref());
            let mut resp = Response::new(Body::from_stream(blob_read_stream(download.stream)));
            *resp.status_mut() = StatusCode::OK;
            let headers = resp.headers_mut();
            headers.insert(header::CONTENT_TYPE, content_type);
            if let Ok(len_value) = HeaderValue::from_str(&download.size_bytes.to_string()) {
                headers.insert(header::CONTENT_LENGTH, len_value);
            }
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

fn blob_read_stream(stream: BlobStream) -> impl Stream<Item = io::Result<Bytes>> + Send {
    stream::try_unfold(stream, |mut reader| async move {
        let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        Ok(Some((Bytes::from(buf), reader)))
    })
}

fn sanitize_content_type(raw: Option<&str>) -> HeaderValue {
    let fallback = || HeaderValue::from_static("application/octet-stream");
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback();
    };
    if value.bytes().any(|b| b.is_ascii_control()) {
        return fallback();
    }
    HeaderValue::from_str(value).unwrap_or_else(|_| fallback())
}

/// Handles `PUT /v1/blobs/{sha256}` (streaming staged blob upload).
///
/// Returns `201 Created` for a newly staged blob, `200 OK` when an identical
/// staged blob already existed, and `501 Not Implemented` when the hub is
/// deployed read-only without blob staging.
pub(crate) async fn handle_blob_put(
    State(state): State<AppState>,
    Path(raw_sha256): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let principal = match state.auth.principal(&headers).await {
        Ok(principal) => principal,
        Err(err) => return err.into_response(),
    };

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
