//! Concrete `SyncTransport` over HTTP matching `crates/lattice-sync`'s routes.
//!
//! Endpoints:
//! - `GET  /healthz`
//! - `POST /v1/sync/devices/register`
//! - `POST /v1/sync/push`
//! - `POST /v1/sync/pull`
//! - `POST /v1/sync/ack`
//! - `POST /v1/sync/conflicts/resolve`
//! - `GET  /v1/sync/status/{device_id}`

use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::AUTHORIZATION;
use reqwest::{redirect, Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use lattice_core::shared::error::{AppError, Result};

use super::types::{
    AckRequest, AckResponse, DeviceResponse, HealthResponse, PullChangesRequest,
    PullChangesResponse, PushChangesRequest, PushChangesResponse, RegisterDeviceRequest,
    RemoteSyncStatusResponse, ResolveConflictRequest, SyncTransport,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
struct ServerErrorBody {
    error: String,
}

/// Validates and normalizes a user-provided sync server base URL.
pub fn normalize_server_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Sync server URL cannot be empty".to_string(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|e| AppError::InvalidInput(format!("Invalid sync server URL: {e}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(AppError::InvalidInput(format!(
                "Sync server URL must use http:// or https:// (got `{scheme}`)"
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(AppError::InvalidInput(
            "Sync server URL must include a hostname".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::InvalidInput(
            "Sync server URL must not embed credentials; use the bearer token field".to_string(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(AppError::InvalidInput(
            "Sync server URL must not include a query string or fragment".to_string(),
        ));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

/// Validates a bearer token against `lattice-sync`'s authentication constraints.
pub fn validate_bearer_token(token: &str) -> Result<()> {
    if token.len() < 32 {
        return Err(AppError::InvalidInput(
            "Bearer token must be at least 32 characters long".to_string(),
        ));
    }
    if token.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(AppError::InvalidInput(
            "Bearer token must not contain whitespace".to_string(),
        ));
    }
    Ok(())
}

/// HTTP client implementing `SyncTransport` against a `lattice-sync` server.
#[derive(Clone)]
pub struct HttpSyncTransport {
    client: Client,
}

impl std::fmt::Debug for HttpSyncTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpSyncTransport").finish_non_exhaustive()
    }
}

impl Default for HttpSyncTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpSyncTransport {
    pub fn new() -> Self {
        // Disable redirects so `Authorization: Bearer` can never be forwarded
        // to an unintended origin by a 3xx response.
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { client }
    }

    fn endpoint(server_url: &str, path: &str) -> Result<String> {
        let base = normalize_server_url(server_url)?;
        Ok(format!("{base}{path}"))
    }

    async fn parse_response<T: DeserializeOwned>(response: Response) -> Result<T> {
        let status = response.status();
        if status.is_success() {
            return response.json::<T>().await.map_err(|e| {
                AppError::Serialization(format!("Invalid JSON response from sync server: {e}"))
            });
        }
        Err(Self::map_error_status(status, response).await)
    }

    async fn ensure_ok(response: Response) -> Result<()> {
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        Err(Self::map_error_status(status, response).await)
    }

    async fn map_error_status(status: StatusCode, response: Response) -> AppError {
        let detail = match response.text().await {
            Ok(text) => serde_json::from_str::<ServerErrorBody>(&text)
                .map(|body| body.error)
                .unwrap_or_else(|_| {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        status
                            .canonical_reason()
                            .unwrap_or("request failed")
                            .to_string()
                    } else {
                        trimmed.chars().take(240).collect()
                    }
                }),
            Err(_) => status
                .canonical_reason()
                .unwrap_or("request failed")
                .to_string(),
        };

        match status {
            StatusCode::UNAUTHORIZED => AppError::PermissionDenied(
                "Sync server rejected the bearer token (401 Unauthorized)".to_string(),
            ),
            StatusCode::BAD_REQUEST => {
                AppError::InvalidInput(format!("Sync server rejected request: {detail}"))
            }
            StatusCode::NOT_FOUND => {
                AppError::NotFound(format!("Sync server resource not found: {detail}"))
            }
            StatusCode::CONFLICT => {
                AppError::InvalidData(format!("Sync conflict on server: {detail}"))
            }
            _ => AppError::HttpStatus {
                status: status.as_u16(),
                message: format!("Sync server error ({}): {detail}", status.as_u16()),
            },
        }
    }

    async fn post_json<Req: Serialize, Res: DeserializeOwned>(
        &self,
        server_url: &str,
        path: &str,
        bearer_token: &str,
        body: &Req,
    ) -> Result<Res> {
        let url = Self::endpoint(server_url, path)?;
        let response = self
            .client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {bearer_token}"))
            .json(body)
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Sync request to {path} failed: {e}")))?;
        Self::parse_response(response).await
    }
}

#[async_trait]
impl SyncTransport for HttpSyncTransport {
    async fn healthz(&self, server_url: &str) -> Result<HealthResponse> {
        let url = Self::endpoint(server_url, "/healthz")?;
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Sync server unreachable: {e}")))?;
        Self::parse_response(response).await
    }

    async fn register_device(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &RegisterDeviceRequest,
    ) -> Result<DeviceResponse> {
        self.post_json(
            server_url,
            "/v1/sync/devices/register",
            bearer_token,
            request,
        )
        .await
    }

    async fn push_changes(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &PushChangesRequest,
    ) -> Result<PushChangesResponse> {
        self.post_json(server_url, "/v1/sync/push", bearer_token, request)
            .await
    }

    async fn pull_changes(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &PullChangesRequest,
    ) -> Result<PullChangesResponse> {
        self.post_json(server_url, "/v1/sync/pull", bearer_token, request)
            .await
    }

    async fn ack_checkpoint(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &AckRequest,
    ) -> Result<AckResponse> {
        self.post_json(server_url, "/v1/sync/ack", bearer_token, request)
            .await
    }

    async fn resolve_conflict(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &ResolveConflictRequest,
    ) -> Result<()> {
        let url = Self::endpoint(server_url, "/v1/sync/conflicts/resolve")?;
        let response = self
            .client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {bearer_token}"))
            .json(request)
            .send()
            .await
            .map_err(|e| {
                AppError::Network(format!(
                    "Sync request to /v1/sync/conflicts/resolve failed: {e}"
                ))
            })?;
        Self::ensure_ok(response).await
    }

    async fn get_status(
        &self,
        server_url: &str,
        bearer_token: &str,
        device_id: Uuid,
    ) -> Result<RemoteSyncStatusResponse> {
        let path = format!("/v1/sync/status/{device_id}");
        let url = Self::endpoint(server_url, &path)?;
        let response = self
            .client
            .get(&url)
            .header(AUTHORIZATION, format!("Bearer {bearer_token}"))
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Sync request to {path} failed: {e}")))?;
        Self::parse_response(response).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const VALID_TOKEN: &str = "test-bearer-token-that-is-at-least-32-chars-long";

    #[test]
    fn normalizes_and_validates_server_urls() {
        assert_eq!(
            normalize_server_url("https://sync.example.com/").unwrap(),
            "https://sync.example.com"
        );
        assert_eq!(
            normalize_server_url("  http://127.0.0.1:8080/ ").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(normalize_server_url("").is_err());
        assert!(normalize_server_url("ftp://sync.example.com").is_err());
        assert!(normalize_server_url("https://user:pass@sync.example.com").is_err());
        assert!(normalize_server_url("https://sync.example.com?foo=bar").is_err());
    }

    #[test]
    fn validates_bearer_token_rules() {
        assert!(validate_bearer_token(VALID_TOKEN).is_ok());
        assert!(validate_bearer_token("too-short").is_err());
        assert!(
            validate_bearer_token("token with spaces that is more than 32 characters long")
                .is_err()
        );
    }

    #[tokio::test]
    async fn transport_sends_bearer_header_and_maps_unauthorized() {
        let server = MockServer::start().await;
        let device_id = Uuid::new_v4();

        Mock::given(method("GET"))
            .and(path(format!("/v1/sync/status/{device_id}")))
            .and(header("authorization", format!("Bearer {VALID_TOKEN}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_id": device_id,
                "last_acked_seq": 5,
                "pending_conflicts": 1,
                "synced_documents": 12,
                "server_high_watermark_seq": 9
            })))
            .mount(&server)
            .await;

        let transport = HttpSyncTransport::new();
        let status = transport
            .get_status(&server.uri(), VALID_TOKEN, device_id)
            .await
            .expect("status");
        assert_eq!(status.last_acked_seq, 5);
        assert_eq!(status.pending_conflicts, 1);
        assert_eq!(status.synced_documents, 12);
        assert_eq!(status.server_high_watermark_seq, 9);

        let err = transport
            .get_status(
                &server.uri(),
                "wrong-bearer-token-that-is-over-32-chars",
                device_id,
            )
            .await
            .unwrap_err();
        // Wiremock returns 404 when the authorization header matcher doesn't match.
        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[tokio::test]
    async fn transport_maps_401_to_permission_denied() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sync/devices/register"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "error": "unauthorized"
            })))
            .mount(&server)
            .await;

        let transport = HttpSyncTransport::new();
        let err = transport
            .register_device(
                &server.uri(),
                VALID_TOKEN,
                &RegisterDeviceRequest {
                    device_id: Uuid::new_v4(),
                    device_name: "MacBook".to_string(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::PermissionDenied(_)));
    }
}
