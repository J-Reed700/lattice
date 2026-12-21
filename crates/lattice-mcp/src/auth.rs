//! Per-request HTTP authentication and bearer-token helpers.
//!
//! Raw bearer tokens are never cached, logged, or stored; only their SHA-256
//! [`TokenDigest`] is looked up against [`GrantStore`] on every request so
//! revocation and grant tightening take effect immediately.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_hub::domain::{Principal, TokenDigest};
use lattice_hub::ports::GrantStore;
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::json;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Byte length of generated bearer tokens (256 bits of cryptographic entropy).
///
/// Security bound: provides 256-bit brute-force resistance for bearer tokens (§10).
pub const BEARER_TOKEN_BYTES: usize = 32;

/// Axum middleware authenticating requests from headers **before** any body
/// buffering or handler extractor runs, inserting the resolved [`Principal`]
/// into request extensions.
pub async fn require_auth(
    State(auth): State<Arc<dyn Authenticator>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    match auth.principal(request.headers()).await {
        Ok(principal) => {
            request.extensions_mut().insert(principal);
            next.run(request).await
        }
        Err(err) => err.into_response(),
    }
}

/// Authentication error mapped at the HTTP boundary (never inside JSON-RPC results).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AuthError {
    /// Missing, malformed, unknown, or revoked credential.
    ///
    /// Deliberately collapses all failure reasons into one variant so responses
    /// cannot distinguish unknown tokens from revoked tokens.
    #[error("unauthorized")]
    Unauthorized,
    /// Backing credential store failed unexpectedly.
    #[error("authentication store unavailable")]
    Unavailable,
}

impl AuthError {
    /// Converts this error into its canonical HTTP response.
    ///
    /// Every [`Self::Unauthorized`] error emits an identical `401 Unauthorized`
    /// response with `WWW-Authenticate: Bearer`.
    pub fn into_response(self) -> Response {
        match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
                Json(json!({ "error": "unauthorized" })),
            )
                .into_response(),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "auth_unavailable" })),
            )
                .into_response(),
        }
    }
}

/// Pluggable per-request authenticator (bearer tokens in v1; OAuth 2.1 in P4).
#[async_trait]
pub trait Authenticator: Send + Sync {
    /// Authenticates an incoming HTTP request from its headers.
    async fn principal(&self, headers: &HeaderMap) -> Result<Principal, AuthError>;
}

/// Bearer-token authenticator backed directly by [`GrantStore`].
///
/// Performs a live store lookup on **every single HTTP request** with zero
/// caching so revoking a token or narrowing a grant takes effect immediately.
pub struct BearerTokens {
    grants: Arc<dyn GrantStore>,
}

impl BearerTokens {
    /// Creates a [`BearerTokens`] authenticator backed by `grants`.
    pub fn new(grants: Arc<dyn GrantStore>) -> Self {
        Self { grants }
    }
}

#[async_trait]
impl Authenticator for BearerTokens {
    async fn principal(&self, headers: &HeaderMap) -> Result<Principal, AuthError> {
        let raw_token = extract_bearer_token(headers).ok_or(AuthError::Unauthorized)?;
        let digest = hash_token(raw_token);

        let found = self.grants.by_token(&digest).await.map_err(|err| {
            tracing::error!(error = %err, "grant store lookup failed during authentication");
            AuthError::Unavailable
        })?;

        let Some((client_id, grant)) = found else {
            return Err(AuthError::Unauthorized);
        };

        Ok(Principal::from_authenticated(client_id, grant))
    }
}

/// Hashes a raw bearer token using SHA-256 into a redacted [`TokenDigest`].
pub fn hash_token(raw: &str) -> TokenDigest {
    let digest: [u8; TokenDigest::LEN] = Sha256::digest(raw.as_bytes()).into();
    TokenDigest::from_bytes(digest)
}

/// Generates a 256-bit random bearer token (64-char lowercase hex) and its SHA-256 digest.
///
/// The raw token is shown once at provisioning time; persist only the returned [`TokenDigest`].
pub fn generate_bearer_token() -> (String, TokenDigest) {
    let mut bytes = [0u8; BEARER_TOKEN_BYTES];
    OsRng.fill_bytes(&mut bytes);
    let raw = hex::encode(bytes);
    let digest = hash_token(&raw);
    (raw, digest)
}

/// Extracts a single well-formed `Authorization: Bearer <token>` value.
///
/// Matches the `Bearer` scheme case-insensitively (RFC 9110 §11.1), trims
/// surrounding ASCII whitespace around the token, and rejects duplicate
/// `Authorization` headers, empty tokens, or tokens containing whitespace or
/// control characters.
pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let header_value = values.next()?;
    if values.next().is_some() {
        return None;
    }

    let raw = header_value.to_str().ok()?;
    let trimmed = raw.trim();
    let (scheme, rest) = trimmed.split_once(char::is_whitespace)?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }

    let token = rest.trim();
    if token.is_empty()
        || token
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some(token)
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    #[test]
    fn extracts_bearer_token_case_insensitively_and_rejects_malformed() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bEaReR   tok_abc123  "),
        );
        assert_eq!(extract_bearer_token(&headers), Some("tok_abc123"));

        for bad in [
            "",
            "Basic dXNlcjpwYXNz",
            "Bearer",
            "Bearer   ",
            "Bearer tok with spaces",
            "Token tok_abc123",
        ] {
            let mut h = HeaderMap::new();
            if let Ok(v) = HeaderValue::from_str(bad) {
                h.insert(header::AUTHORIZATION, v);
            }
            assert_eq!(extract_bearer_token(&h), None, "should reject `{bad}`");
        }

        let mut dup = HeaderMap::new();
        dup.append(header::AUTHORIZATION, HeaderValue::from_static("Bearer a"));
        dup.append(header::AUTHORIZATION, HeaderValue::from_static("Bearer b"));
        assert_eq!(extract_bearer_token(&dup), None);
    }

    #[test]
    fn generates_256_bit_hex_token_matching_hash_token() {
        let (raw, digest) = generate_bearer_token();
        assert_eq!(raw.len(), BEARER_TOKEN_BYTES * 2);
        assert!(raw.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(hash_token(&raw), digest);
    }
}
