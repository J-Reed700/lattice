use std::convert::Infallible;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Extension, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, HeaderName};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::http::auth::{AuthenticatedPrincipal, ensure_principal_device, extract_bearer_token};
use crate::http::state::AppState;
use crate::sync::events::{RecvOutcome, SyncHubEvent, SyncSubscription};
use crate::sync::service::MAX_ENCRYPTED_CHUNK_BYTES;
use crate::sync::types::{
    AckRequest, AckResponse, ChunkUploadResponse, ListConflictsResponse, PullChangesRequest,
    PullChangesResponse, PushChangesRequest, PushChangesResponse, RegisterDeviceRequest,
    ResolveConflictRequest, RevokeDeviceResponse, SyncStatusResponse,
};

const HEADER_CHUNK_SHA256: &str = "x-chunk-sha256";
const HEADER_LAST_EVENT_ID: &str = "last-event-id";
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Default, Deserialize)]
struct PullQuery {
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ListConflictsQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamQuery {
    #[serde(default)]
    since_seq: Option<i64>,
    #[serde(default)]
    device_id: Option<Uuid>,
}

pub fn routes() -> Router<AppState> {
    let chunk_routes = Router::new()
        .route(
            "/chunks/{chunk_hash}",
            put(put_chunk).get(get_chunk).head(head_chunk),
        )
        .layer(DefaultBodyLimit::max(MAX_ENCRYPTED_CHUNK_BYTES));

    Router::new()
        .route("/devices/register", post(register_device))
        .route("/devices/{device_id}/revoke", post(revoke_device))
        .route("/push", post(push_changes))
        .route("/pull", post(pull_changes))
        .route("/conflicts", get(list_conflicts))
        .route("/ack", post(ack_checkpoint))
        .route("/conflicts/resolve", post(resolve_conflict))
        .route("/status/{device_id}", get(get_status))
        .route("/stream", get(stream_deltas))
        .merge(chunk_routes)
}

async fn register_device(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Json(request): Json<RegisterDeviceRequest>,
) -> AppResult<Json<crate::sync::types::DeviceResponse>> {
    ensure_principal_device(principal, request.device_id)?;
    // The server token is matched first, so a device using it could never be
    // told apart or revoked.
    if request
        .device_token
        .as_deref()
        .is_some_and(|token| state.auth.matches_static_token(token))
    {
        return Err(AppError::Validation(
            "device_token must differ from API_BEARER_TOKEN".to_string(),
        ));
    }
    let response = state
        .sync_service
        .register_device(principal.user_id, request)
        .await?;
    Ok(Json(response))
}

async fn revoke_device(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Path(device_id): Path<Uuid>,
) -> AppResult<Json<RevokeDeviceResponse>> {
    let response = state
        .sync_service
        .revoke_device(principal.user_id, device_id)
        .await?;
    Ok(Json(response))
}

async fn push_changes(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Json(request): Json<PushChangesRequest>,
) -> AppResult<Json<PushChangesResponse>> {
    ensure_principal_device(principal, request.device_id)?;
    let response = state
        .sync_service
        .push_changes(principal.user_id, request)
        .await?;
    Ok(Json(response))
}

async fn pull_changes(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Query(query): Query<PullQuery>,
    Json(mut request): Json<PullChangesRequest>,
) -> AppResult<Json<PullChangesResponse>> {
    ensure_principal_device(principal, request.device_id)?;
    if request.conflict_cursor.is_none() {
        request.conflict_cursor = query.cursor;
    }
    let response = state
        .sync_service
        .pull_changes(principal.user_id, request)
        .await?;
    Ok(Json(response))
}

async fn list_conflicts(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Query(query): Query<ListConflictsQuery>,
) -> AppResult<Json<ListConflictsResponse>> {
    let response = state
        .sync_service
        .list_pending_conflicts(principal.user_id, query.cursor, query.limit)
        .await?;
    Ok(Json(response))
}

async fn ack_checkpoint(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Json(request): Json<AckRequest>,
) -> AppResult<Json<AckResponse>> {
    ensure_principal_device(principal, request.device_id)?;
    let response = state
        .sync_service
        .ack_checkpoint(principal.user_id, request)
        .await?;
    Ok(Json(response))
}

async fn resolve_conflict(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Json(request): Json<ResolveConflictRequest>,
) -> AppResult<Json<serde_json::Value>> {
    ensure_principal_device(principal, request.device_id)?;
    state
        .sync_service
        .resolve_conflict(principal.user_id, request)
        .await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

async fn get_status(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Path(device_id): Path<Uuid>,
) -> AppResult<Json<SyncStatusResponse>> {
    ensure_principal_device(principal, device_id)?;
    let response = state
        .sync_service
        .get_status(principal.user_id, device_id)
        .await?;
    Ok(Json(response))
}

async fn put_chunk(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Path(chunk_hash): Path<String>,
    body: Bytes,
) -> AppResult<(StatusCode, Json<ChunkUploadResponse>)> {
    let outcome = state
        .sync_service
        .put_encrypted_chunk(principal.user_id, &chunk_hash, body.to_vec())
        .await?;
    let status = if outcome.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(ChunkUploadResponse {
            chunk_hash: outcome.chunk_hash,
            byte_len: outcome.byte_len,
            created: outcome.created,
        }),
    ))
}

async fn get_chunk(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Path(chunk_hash): Path<String>,
) -> AppResult<Response> {
    let chunk = state
        .sync_service
        .get_encrypted_chunk(principal.user_id, &chunk_hash)
        .await?;
    let headers = chunk_headers(&chunk.chunk_hash, chunk.byte_len)?;
    Ok((StatusCode::OK, headers, Bytes::from(chunk.ciphertext)).into_response())
}

async fn head_chunk(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    Path(chunk_hash): Path<String>,
) -> AppResult<Response> {
    let byte_len = state
        .sync_service
        .head_encrypted_chunk(principal.user_id, &chunk_hash)
        .await?;
    let headers = chunk_headers(&chunk_hash, byte_len)?;
    Ok((StatusCode::OK, headers, Body::empty()).into_response())
}

fn chunk_headers(chunk_hash: &str, byte_len: usize) -> AppResult<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, immutable, max-age=31536000"),
    );
    let len_value = HeaderValue::from_str(&byte_len.to_string())
        .map_err(|error| AppError::Internal(format!("invalid content-length header: {error}")))?;
    headers.insert(CONTENT_LENGTH, len_value);
    let etag_value = HeaderValue::from_str(&format!("\"{chunk_hash}\""))
        .map_err(|error| AppError::Internal(format!("invalid etag header: {error}")))?;
    headers.insert(ETAG, etag_value);
    let sha_value = HeaderValue::from_str(chunk_hash)
        .map_err(|error| AppError::Internal(format!("invalid sha256 header: {error}")))?;
    headers.insert(HeaderName::from_static(HEADER_CHUNK_SHA256), sha_value);
    Ok(headers)
}

fn parse_last_event_id(headers: &HeaderMap) -> AppResult<Option<i64>> {
    let Some(raw) = headers.get(HEADER_LAST_EVENT_ID) else {
        return Ok(None);
    };
    let text = raw
        .to_str()
        .map_err(|_| AppError::Validation("invalid Last-Event-ID header".to_string()))?
        .trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parsed = text.parse::<i64>().map_err(|_| {
        AppError::Validation("Last-Event-ID must be an integer sequence".to_string())
    })?;
    if parsed < 0 {
        return Err(AppError::Validation(
            "Last-Event-ID must be non-negative".to_string(),
        ));
    }
    Ok(Some(parsed))
}

struct SseStreamState {
    sub: SyncSubscription,
    pending_catch_up_seq: Option<i64>,
    last_emitted_seq: i64,
    authenticated_device_id: Option<Uuid>,
    exclude_device_id: Option<Uuid>,
    close_after_emit: bool,
}

fn build_delta_sse_event(
    high_watermark_seq: i64,
    op_count: usize,
    conflict_id: Option<i64>,
    catch_up: bool,
) -> Event {
    let payload = serde_json::json!({
        "high_watermark_seq": high_watermark_seq,
        "op_count": op_count,
        "conflict_id": conflict_id,
        "catch_up": catch_up,
    });
    Event::default()
        .event("delta")
        .id(high_watermark_seq.to_string())
        .data(payload.to_string())
}

fn build_resync_sse_event(skipped: u64) -> Event {
    let payload = serde_json::json!({
        "resync_required": true,
        "skipped": skipped,
    });
    Event::default().event("resync").data(payload.to_string())
}

async fn stream_deltas(
    State(state): State<AppState>,
    Extension(principal): Extension<AuthenticatedPrincipal>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> AppResult<Response> {
    let header_seq = parse_last_event_id(&headers)?;
    let query_seq = query.since_seq.map(|seq| seq.max(0));
    let effective_since_seq = match (header_seq, query_seq) {
        (Some(from_header), Some(from_query)) => from_header.max(from_query),
        (Some(from_header), None) => from_header,
        (None, Some(from_query)) => from_query,
        (None, None) => 0,
    };

    let exclude_device_id = match (principal.device_id, query.device_id) {
        (Some(auth_dev), Some(req_dev)) if auth_dev != req_dev => {
            return Err(AppError::Unauthorized);
        }
        (Some(auth_dev), _) => Some(auth_dev),
        (None, req_dev) => req_dev,
    };

    // Subscribe BEFORE querying the high watermark so no commit between the
    // read and subscription open can be missed.
    let event_hub = state.sync_service.event_hub();
    let sub = event_hub.subscribe(principal.user_id);
    // The bearer check ran before the subscription, so a revocation in between
    // reached neither.
    if let Some(device_id) = principal.device_id {
        let token = extract_bearer_token(&headers)?;
        let device = state.sync_service.authenticate_device_token(token).await?;
        if device.is_none_or(|device| device.device_id != device_id) {
            return Err(AppError::Unauthorized);
        }
    }
    let current_watermark = state
        .sync_service
        .get_high_watermark(principal.user_id)
        .await?;
    let is_shutdown = event_hub.is_shutdown();
    let pending_catch_up_seq =
        (!is_shutdown && current_watermark > effective_since_seq).then_some(current_watermark);

    let initial_state = SseStreamState {
        sub,
        pending_catch_up_seq,
        last_emitted_seq: effective_since_seq,
        authenticated_device_id: principal.device_id,
        exclude_device_id,
        close_after_emit: is_shutdown,
    };

    let stream = futures_util::stream::unfold(initial_state, |mut stream_state| async move {
        if stream_state.close_after_emit {
            return None;
        }
        if let Some(catch_up_seq) = stream_state.pending_catch_up_seq.take() {
            stream_state.last_emitted_seq = stream_state.last_emitted_seq.max(catch_up_seq);
            let event = build_delta_sse_event(catch_up_seq, 0, None, true);
            return Some((Ok::<Event, Infallible>(event), stream_state));
        }

        loop {
            match stream_state.sub.recv().await {
                RecvOutcome::Event(SyncHubEvent::DeviceRevoked { device_id, .. }) => {
                    if stream_state.authenticated_device_id == Some(device_id) {
                        return None;
                    }
                }
                RecvOutcome::Event(SyncHubEvent::Delta(delta)) => {
                    if stream_state.exclude_device_id == Some(delta.device_id) {
                        continue;
                    }
                    if delta.high_watermark_seq <= stream_state.last_emitted_seq {
                        continue;
                    }
                    stream_state.last_emitted_seq = delta.high_watermark_seq;
                    let event = build_delta_sse_event(
                        delta.high_watermark_seq,
                        delta.op_count,
                        delta.conflict_id,
                        false,
                    );
                    return Some((Ok::<Event, Infallible>(event), stream_state));
                }
                RecvOutcome::Lagged(skipped) => {
                    if stream_state.authenticated_device_id.is_some() {
                        // Force device-authenticated clients to reconnect after resync
                        // so a lagged buffer can never mask an intermediate revocation.
                        stream_state.close_after_emit = true;
                    }
                    let event = build_resync_sse_event(skipped);
                    return Some((Ok::<Event, Infallible>(event), stream_state));
                }
                RecvOutcome::Closed => {
                    return None;
                }
            }
        }
    });

    Ok(Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(SSE_KEEPALIVE_INTERVAL)
                .text("keepalive"),
        )
        .into_response())
}
