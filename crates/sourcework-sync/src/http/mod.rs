pub mod auth;
mod error;
pub mod routes;
pub mod state;

use axum::extract::{Request, State};
use axum::http::{
    Method, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, ETAG, HOST, HeaderName},
};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Router, middleware};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use self::state::AppState;

/// Returns `true` when `bind_host` names a loopback interface (`127.0.0.1`,
/// `::1`, or `localhost`).
pub fn is_loopback_bind(bind_host: &str) -> bool {
    let trimmed = bind_host.trim().trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Returns `true` when an HTTP `Host` header value refers to a loopback host
/// (ignoring an optional `:port` suffix). Guards loopback-bound listeners
/// against DNS-rebinding attacks from untrusted web pages.
pub fn is_loopback_host_header(host_header: &str) -> bool {
    let trimmed = host_header.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host_only = if let Some(rest) = trimmed.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ipv6, "")) => ipv6,
            Some((ipv6, suffix)) => match suffix.strip_prefix(':') {
                Some(port) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => ipv6,
                _ => return false,
            },
            None => return false,
        }
    } else if let Some((host, port)) = trimmed.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        host
    } else {
        trimmed
    };
    is_loopback_bind(host_only)
}

async fn validate_loopback_host(
    State(enforce): State<bool>,
    request: Request,
    next: Next,
) -> Response {
    if enforce {
        let mut hosts = request.headers().get_all(HOST).iter();
        let valid = match (hosts.next(), hosts.next()) {
            (Some(host), None) => host.to_str().map(is_loopback_host_header).unwrap_or(false),
            _ => false,
        };
        if !valid {
            return (StatusCode::FORBIDDEN, "Disallowed Host header").into_response();
        }
    }
    next.run(request).await
}

pub fn router(state: AppState) -> Router {
    let enforce_loopback = state.enforce_loopback_host;
    let sync_routes = routes::sync::routes().route_layer(middleware::from_fn_with_state(
        state.clone(),
        auth::require_bearer,
    ));
    Router::new()
        .nest("/v1/sync", sync_routes)
        .route("/healthz", axum::routing::get(routes::health::healthz))
        .layer(
            CorsLayer::new()
                .allow_origin(state.cors_allowed_origins.clone())
                .allow_methods([Method::GET, Method::POST, Method::PUT, Method::HEAD])
                .allow_headers([
                    AUTHORIZATION,
                    CONTENT_TYPE,
                    HeaderName::from_static("last-event-id"),
                ])
                .expose_headers([ETAG, HeaderName::from_static("x-chunk-sha256")]),
        )
        // Outer layer runs before CORS so forged Host preflight OPTIONS are rejected.
        .layer(middleware::from_fn_with_state(
            enforce_loopback,
            validate_loopback_host,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::{HeaderValue, Method, Request, StatusCode, header::AUTHORIZATION};
    use chrono::{DateTime, Utc};
    use futures_util::StreamExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::{is_loopback_bind, is_loopback_host_header, router};
    use crate::error::{AppError, AppResult};
    use crate::http::auth::AuthConfig;
    use crate::http::state::AppState;
    use crate::persistence::db::Database;
    use crate::sync::crypto::sha256_hex;
    use crate::sync::events::SyncEventHub;
    use crate::sync::repository::{
        AckResult, ChunkPutOutcome, DeviceCredentialRegistration, DeviceRecord,
        PendingConflictsPage, PullBatch, PullChangesParams, PushBatchResult, ResolveConflictParams,
        StoredChunk, SyncDeviceAuthRecord, SyncRepository,
    };
    use crate::sync::service::SyncServiceImpl;
    use crate::sync::types::{
        ConflictCursor, ConflictInfo, ConflictStatus, PushChange, SyncStatusResponse,
    };

    const STATIC_TOKEN: &str = "static-admin-bearer-token-with-sufficient-length-0123456789";

    #[derive(Default)]
    struct InMemoryRepo {
        chunks: Mutex<HashMap<(i64, String), Vec<u8>>>,
        sync_devices: Mutex<HashMap<Uuid, SyncDeviceAuthRecord>>,
        conflicts: Mutex<Vec<ConflictInfo>>,
        watermark: Mutex<i64>,
    }

    #[async_trait]
    impl SyncRepository for InMemoryRepo {
        async fn upsert_device_with_auth(
            &self,
            user_id: i64,
            device_id: Uuid,
            device_name: String,
            auth: Option<DeviceCredentialRegistration>,
        ) -> AppResult<DeviceRecord> {
            if let Some(cred) = auth {
                self.sync_devices.lock().unwrap().insert(
                    device_id,
                    SyncDeviceAuthRecord {
                        device_id,
                        user_id,
                        token_hash: cred.token_hash,
                        public_key: cred.public_key,
                        revoked_at: None,
                        created_at: Utc::now(),
                        last_seen_at: Utc::now(),
                    },
                );
            }
            Ok(DeviceRecord {
                id: 1,
                user_id,
                device_uuid: device_id,
                device_name,
                last_seen_at: Utc::now(),
                created_at: Utc::now(),
            })
        }

        async fn get_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DeviceRecord> {
            Ok(DeviceRecord {
                id: 1,
                user_id,
                device_uuid: device_id,
                device_name: "device".into(),
                last_seen_at: Utc::now(),
                created_at: Utc::now(),
            })
        }

        async fn find_active_device_by_token_hash(
            &self,
            token_hash: &str,
        ) -> AppResult<Option<SyncDeviceAuthRecord>> {
            Ok(self
                .sync_devices
                .lock()
                .unwrap()
                .values()
                .find(|row| row.token_hash == token_hash && row.revoked_at.is_none())
                .cloned())
        }

        async fn revoke_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DateTime<Utc>> {
            let mut guard = self.sync_devices.lock().unwrap();
            let Some(record) = guard.get_mut(&device_id) else {
                return Err(AppError::NotFound("sync device not found".into()));
            };
            if record.user_id != user_id {
                return Err(AppError::NotFound("sync device not found".into()));
            }
            let revoked_at = record.revoked_at.unwrap_or_else(Utc::now);
            record.revoked_at = Some(revoked_at);
            Ok(revoked_at)
        }

        async fn pull_changes_page(&self, params: PullChangesParams) -> AppResult<PullBatch> {
            let page = self
                .list_pending_conflicts(
                    params.user_id,
                    params.conflict_cursor,
                    params.conflict_limit,
                )
                .await?;
            let watermark = *self.watermark.lock().unwrap();
            Ok(PullBatch {
                changes: vec![],
                conflicts: page.conflicts,
                next_seq: params.since_seq.max(watermark),
                next_cursor: page.next_cursor,
            })
        }

        async fn list_pending_conflicts(
            &self,
            _user_id: i64,
            cursor: Option<ConflictCursor>,
            limit: i64,
        ) -> AppResult<PendingConflictsPage> {
            let guard = self.conflicts.lock().unwrap();
            let mut filtered: Vec<ConflictInfo> = guard
                .iter()
                .filter(|item| match cursor {
                    Some(after) => (item.created_at, item.id) > (after.created_at, after.id),
                    None => true,
                })
                .cloned()
                .collect();
            let limit_usize = usize::try_from(limit.max(1)).unwrap_or(1);
            let has_more = filtered.len() > limit_usize;
            if has_more {
                filtered.truncate(limit_usize);
            }
            let next_cursor = if has_more {
                filtered
                    .last()
                    .map(|last| ConflictCursor::new(last.created_at, last.id).encode())
            } else {
                None
            };
            Ok(PendingConflictsPage {
                conflicts: filtered,
                next_cursor,
            })
        }

        async fn push_changes(
            &self,
            _user_id: i64,
            _device_id: Uuid,
            changes: Vec<PushChange>,
        ) -> AppResult<PushBatchResult> {
            let mut wm = self.watermark.lock().unwrap();
            let count = changes.len();
            *wm += i64::try_from(count).unwrap_or(0);
            Ok(PushBatchResult {
                accepted_paths: changes.into_iter().map(|c| c.path).collect(),
                conflicts: vec![],
                high_watermark_seq: *wm,
                newly_applied_count: count,
            })
        }

        async fn ack_checkpoint(
            &self,
            _user_id: i64,
            _device_id: Uuid,
            ack_seq: i64,
        ) -> AppResult<AckResult> {
            Ok(AckResult {
                last_acked_seq: ack_seq,
            })
        }

        async fn resolve_conflict_with_params(
            &self,
            _params: ResolveConflictParams,
        ) -> AppResult<Option<i64>> {
            let mut wm = self.watermark.lock().unwrap();
            *wm += 1;
            Ok(Some(*wm))
        }

        async fn get_status(
            &self,
            _user_id: i64,
            device_id: Uuid,
        ) -> AppResult<SyncStatusResponse> {
            Ok(SyncStatusResponse {
                device_id,
                last_acked_seq: 0,
                pending_conflicts: 0,
                synced_documents: 0,
                server_high_watermark_seq: *self.watermark.lock().unwrap(),
            })
        }

        async fn get_high_watermark(&self, _user_id: i64) -> AppResult<i64> {
            Ok(*self.watermark.lock().unwrap())
        }

        async fn put_encrypted_chunk(
            &self,
            user_id: i64,
            chunk_hash: &str,
            ciphertext: Vec<u8>,
        ) -> AppResult<ChunkPutOutcome> {
            let byte_len = ciphertext.len();
            let mut guard = self.chunks.lock().unwrap();
            let key = (user_id, chunk_hash.to_string());
            let created = if let std::collections::hash_map::Entry::Vacant(entry) = guard.entry(key)
            {
                entry.insert(ciphertext);
                true
            } else {
                false
            };
            Ok(ChunkPutOutcome {
                chunk_hash: chunk_hash.to_string(),
                byte_len,
                created,
            })
        }

        async fn get_encrypted_chunk(
            &self,
            user_id: i64,
            chunk_hash: &str,
        ) -> AppResult<Option<StoredChunk>> {
            Ok(self
                .chunks
                .lock()
                .unwrap()
                .get(&(user_id, chunk_hash.to_string()))
                .cloned()
                .map(|ciphertext| {
                    let byte_len = ciphertext.len();
                    StoredChunk {
                        chunk_hash: chunk_hash.to_string(),
                        ciphertext,
                        byte_len,
                    }
                }))
        }

        async fn head_encrypted_chunk(
            &self,
            user_id: i64,
            chunk_hash: &str,
        ) -> AppResult<Option<usize>> {
            Ok(self
                .chunks
                .lock()
                .unwrap()
                .get(&(user_id, chunk_hash.to_string()))
                .map(Vec::len))
        }
    }

    fn test_app(repo: Arc<InMemoryRepo>) -> (axum::Router, Arc<SyncEventHub>) {
        let hub = Arc::new(SyncEventHub::new());
        let service = Arc::new(SyncServiceImpl::with_event_hub(repo, Arc::clone(&hub)));
        let url = "postgres://postgres:postgres@127.0.0.1:5432/unused";
        let db = Database::connect_lazy(url).unwrap();
        let state = AppState::new(
            db,
            service,
            AuthConfig::new(STATIC_TOKEN, 77).unwrap(),
            vec![HeaderValue::from_static("http://localhost:5173")],
        );
        (router(state), hub)
    }

    #[test]
    fn loopback_host_header_allows_only_loopback_hosts() {
        assert!(is_loopback_bind("127.0.0.1"));
        assert!(is_loopback_bind("::1"));
        assert!(is_loopback_bind("localhost"));
        assert!(!is_loopback_bind("0.0.0.0"));

        assert!(is_loopback_host_header("localhost"));
        assert!(is_loopback_host_header("localhost:8080"));
        assert!(is_loopback_host_header("127.0.0.1:8080"));
        assert!(is_loopback_host_header("[::1]:8080"));
        assert!(is_loopback_host_header("[::1]"));

        assert!(!is_loopback_host_header("[::1]:"));
        assert!(!is_loopback_host_header("[::1]:abc"));
        assert!(!is_loopback_host_header("evil.example:8080"));
        assert!(!is_loopback_host_header("127.0.0.1.evil.example"));
        assert!(!is_loopback_host_header("localhost.evil.example:8080"));
        assert!(!is_loopback_host_header(""));
    }

    #[tokio::test]
    async fn chunk_endpoints_enforce_sha256_idempotency_and_head() {
        let repo = Arc::new(InMemoryRepo::default());
        let (app, _hub) = test_app(repo);

        let payload = b"encrypted-fastcdc-chunk-payload".to_vec();
        let hash = sha256_hex(&payload);
        let wrong_hash = sha256_hex(b"different-bytes");

        // Mismatched hash rejected with 400.
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v1/sync/chunks/{wrong_hash}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // First upload returns 201 Created.
        let put_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v1/sync/chunks/{hash}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_resp.status(), StatusCode::CREATED);

        // Duplicate upload is idempotent and returns 200 OK.
        let dup_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v1/sync/chunks/{hash}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), StatusCode::OK);

        // HEAD returns length without body.
        let head_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::HEAD)
                    .uri(format!("/v1/sync/chunks/{hash}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(
            head_resp.headers().get("content-length").unwrap(),
            &payload.len().to_string()
        );
        assert_eq!(head_resp.headers().get("x-chunk-sha256").unwrap(), &hash);

        // GET returns exact ciphertext bytes.
        let get_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/sync/chunks/{hash}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(get_resp.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), payload.as_slice());
    }

    #[tokio::test]
    async fn device_bearer_token_authenticates_blocks_impersonation_and_revokes_instantly() {
        let repo = Arc::new(InMemoryRepo::default());
        let (app, _hub) = test_app(repo);

        let device_a = Uuid::now_v7();
        let device_b = Uuid::now_v7();
        let device_token = "per-device-secret-token-with-high-entropy-0123456789abcdef";

        // Register device A with per-device token using the server bootstrap bearer token.
        let reg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/sync/devices/register")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "device_id": device_a,
                            "device_name": "Studio Mac",
                            "device_token": device_token,
                            "public_key": "ed25519:studio-key"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::OK);

        // Device A can query its own status with its per-device token.
        let own_status = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/sync/status/{device_a}"))
                    .header(AUTHORIZATION, format!("Bearer {device_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(own_status.status(), StatusCode::OK);

        // Device A cannot impersonate Device B.
        let impersonate = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/sync/status/{device_b}"))
                    .header(AUTHORIZATION, format!("Bearer {device_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(impersonate.status(), StatusCode::UNAUTHORIZED);

        // Revoke Device A.
        let revoke_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v1/sync/devices/{device_a}/revoke"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoke_resp.status(), StatusCode::OK);

        // Device A's bearer token is rejected immediately.
        let after_revoke = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/sync/status/{device_a}"))
                    .header(AUTHORIZATION, format!("Bearer {device_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn conflict_cursor_query_param_pages_through_all_conflicts() {
        let repo = Arc::new(InMemoryRepo::default());
        let base_ts = DateTime::<Utc>::from_timestamp_micros(1_735_689_600_000_000).unwrap();
        {
            let mut conflicts = repo.conflicts.lock().unwrap();
            for idx in 1..=5_i64 {
                conflicts.push(ConflictInfo {
                    id: idx,
                    path: format!("doc-{idx}.md"),
                    server_version: Some(1),
                    incoming_base_version: Some(0),
                    status: ConflictStatus::Pending,
                    created_at: base_ts + chrono::Duration::seconds(idx),
                    resolved_at: None,
                    envelope: None,
                });
            }
        }
        let (app, _hub) = test_app(repo);

        // Page 1 via GET /v1/sync/conflicts?limit=2
        let page1_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/sync/conflicts?limit=2")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(page1_resp.status(), StatusCode::OK);
        let page1: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(page1_resp.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(page1["conflicts"].as_array().unwrap().len(), 2);
        let cursor1 = page1["next_cursor"].as_str().unwrap().to_string();

        // Page 2 via POST /v1/sync/pull?cursor=<cursor1>
        let device_id = Uuid::now_v7();
        let pull_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v1/sync/pull?cursor={cursor1}"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "device_id": device_id,
                            "since_seq": 0,
                            "limit": 10,
                            "conflict_limit": 10
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pull_resp.status(), StatusCode::OK);
        let page2: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(pull_resp.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        let items = page2["conflicts"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["id"], 3);
        assert_eq!(items[2]["id"], 5);
        assert!(page2.get("next_cursor").is_none());
    }

    #[tokio::test]
    async fn sse_stream_delivers_catch_up_and_live_delta_wakeups() {
        let repo = Arc::new(InMemoryRepo::default());
        *repo.watermark.lock().unwrap() = 5;
        let (app, _hub) = test_app(repo);

        // Open SSE stream with Last-Event-ID: 2 (behind watermark 5 -> immediate catch-up).
        let stream_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/sync/stream")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("last-event-id", "2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stream_resp.status(), StatusCode::OK);
        assert!(
            stream_resp
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );

        let mut body_stream = stream_resp.into_body().into_data_stream();
        let first_frame = tokio::time::timeout(Duration::from_secs(2), body_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let first_text = std::str::from_utf8(&first_frame).unwrap();
        assert!(first_text.contains("event: delta"), "{first_text}");
        assert!(first_text.contains("id: 5"), "{first_text}");
        assert!(first_text.contains("\"catch_up\":true"), "{first_text}");

        // Push a new op and verify live SSE wakeup arrives immediately.
        let writer = Uuid::now_v7();
        let push_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/sync/push")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "device_id": writer,
                            "changes": [{
                                "client_op_id": Uuid::now_v7(),
                                "action": "create",
                                "path": "live-note.md",
                                "title": null,
                                "content": null,
                                "content_hash": null,
                                "base_version": 0
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(push_resp.status(), StatusCode::OK);

        let live_frame = tokio::time::timeout(Duration::from_secs(2), body_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let live_text = std::str::from_utf8(&live_frame).unwrap();
        assert!(live_text.contains("event: delta"), "{live_text}");
        assert!(live_text.contains("id: 6"), "{live_text}");
        assert!(live_text.contains("\"catch_up\":false"), "{live_text}");
    }

    #[tokio::test]
    async fn sse_stream_disconnects_on_device_revoke_and_shutdown_and_prunes_channel() {
        let repo = Arc::new(InMemoryRepo::default());
        let (app, hub) = test_app(repo);

        let device_a = Uuid::now_v7();
        let device_token = "sse-device-secret-token-with-sufficient-entropy-0123456789";

        let reg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/sync/devices/register")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "device_id": device_a,
                            "device_name": "SSE Device",
                            "device_token": device_token
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::OK);

        // Open SSE stream using device A's per-device bearer token.
        let stream_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/sync/stream")
                    .header(AUTHORIZATION, format!("Bearer {device_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stream_resp.status(), StatusCode::OK);
        assert_eq!(hub.channel_count(), 1);
        let mut device_stream = stream_resp.into_body().into_data_stream();

        // Revoking device A immediately closes its active SSE stream.
        let revoke_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v1/sync/devices/{device_a}/revoke"))
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoke_resp.status(), StatusCode::OK);

        let closed = tokio::time::timeout(Duration::from_secs(2), device_stream.next())
            .await
            .unwrap();
        assert!(closed.is_none(), "revoked device SSE stream must close");
        drop(device_stream);
        assert_eq!(hub.channel_count(), 0);

        // Open a second SSE stream with the static token and verify graceful shutdown closes it.
        let static_stream_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/sync/stream")
                    .header(AUTHORIZATION, format!("Bearer {STATIC_TOKEN}"))
                    .header("origin", "http://localhost:5173")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(static_stream_resp.status(), StatusCode::OK);
        let exposed = static_stream_resp
            .headers()
            .get("access-control-expose-headers")
            .unwrap()
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert!(exposed.contains("etag"), "{exposed}");
        assert!(exposed.contains("x-chunk-sha256"), "{exposed}");

        let mut static_stream = static_stream_resp.into_body().into_data_stream();
        hub.shutdown();
        let after_shutdown = tokio::time::timeout(Duration::from_secs(2), static_stream.next())
            .await
            .unwrap();
        assert!(
            after_shutdown.is_none(),
            "SSE stream must close cleanly on hub shutdown"
        );
        drop(static_stream);
        assert_eq!(hub.channel_count(), 0);
    }
}
