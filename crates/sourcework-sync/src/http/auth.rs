use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, header::AUTHORIZATION},
    middleware::Next,
    response::Response,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::http::state::AppState;

/// One server-configured opaque bearer credential mapped to one tenant.
/// Used as a fail-closed fallback alongside hashed per-device bearer tokens in
/// `sync_devices`; clients cannot select or override its tenant identity.
#[derive(Clone)]
pub struct AuthConfig {
    token: Arc<str>,
    user_id: i64,
}

impl AuthConfig {
    pub fn new(token: impl Into<String>, user_id: i64) -> anyhow::Result<Self> {
        let token = token.into();
        anyhow::ensure!(
            token.len() >= 32,
            "API_BEARER_TOKEN must contain at least 32 bytes"
        );
        anyhow::ensure!(
            !token.bytes().any(|byte| byte.is_ascii_whitespace()),
            "API_BEARER_TOKEN must not contain whitespace"
        );
        anyhow::ensure!(user_id > 0, "API_USER_ID must be a positive integer");
        Ok(Self {
            token: Arc::from(token),
            user_id,
        })
    }

    pub fn user_id(&self) -> i64 {
        self.user_id
    }

    pub fn matches_static_token(&self, supplied: &str) -> bool {
        let supplied = supplied.as_bytes();
        let expected = self.token.as_bytes();
        supplied.len() == expected.len() && bool::from(supplied.ct_eq(expected))
    }

    pub fn principal_from_headers(&self, headers: &HeaderMap) -> AppResult<AuthenticatedPrincipal> {
        let supplied = extract_bearer_token(headers)?;
        if !self.matches_static_token(supplied) {
            return Err(AppError::Unauthorized);
        }
        Ok(AuthenticatedPrincipal {
            user_id: self.user_id,
            device_id: None,
        })
    }
}

pub fn extract_bearer_token(headers: &HeaderMap) -> AppResult<&str> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let value = values.next().ok_or(AppError::Unauthorized)?;
    if values.next().is_some() {
        return Err(AppError::Unauthorized);
    }
    let value = value.to_str().map_err(|_| AppError::Unauthorized)?;
    let (scheme, supplied) = value.split_once(' ').ok_or(AppError::Unauthorized)?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || supplied.is_empty()
        || supplied.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return Err(AppError::Unauthorized);
    }
    Ok(supplied)
}

/// Validates either the server-configured `API_BEARER_TOKEN` fallback or an
/// active (non-revoked) per-device bearer token stored hashed in `sync_devices`.
pub async fn require_bearer(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let supplied = extract_bearer_token(request.headers())?;
    let principal = if state.auth.matches_static_token(supplied) {
        AuthenticatedPrincipal {
            user_id: state.auth.user_id(),
            device_id: None,
        }
    } else if let Some(record) = state
        .sync_service
        .authenticate_device_token(supplied)
        .await?
    {
        AuthenticatedPrincipal {
            user_id: record.user_id,
            device_id: Some(record.device_id),
        }
    } else {
        return Err(AppError::Unauthorized);
    };

    request.extensions_mut().insert(principal);
    Ok(next.run(request).await)
}

/// Prevents a device-scoped bearer credential from acting on behalf of another
/// device UUID within the same tenant.
pub fn ensure_principal_device(
    principal: AuthenticatedPrincipal,
    target_device_id: Uuid,
) -> AppResult<()> {
    if let Some(authenticated_device_id) = principal.device_id
        && authenticated_device_id != target_device_id
    {
        return Err(AppError::Unauthorized);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthenticatedPrincipal {
    pub user_id: i64,
    /// `Some(device_id)` when authenticated via a per-device credential in
    /// `sync_devices`; `None` when using the server-level `API_BEARER_TOKEN`.
    pub device_id: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "fixture-bearer-token-that-is-long-enough-0123456789";

    fn auth() -> AuthConfig {
        AuthConfig::new(TOKEN, 73).unwrap()
    }

    #[test]
    fn missing_or_invalid_bearer_credentials_are_unauthorized() {
        for header in [
            None,
            Some("Basic abc"),
            Some("Bearer wrong-token"),
            Some("Bearer "),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(value) = header {
                headers.insert(AUTHORIZATION, value.parse().unwrap());
            }
            assert!(matches!(
                auth().principal_from_headers(&headers),
                Err(AppError::Unauthorized)
            ));
        }
        let mut duplicate = HeaderMap::new();
        duplicate.append(AUTHORIZATION, format!("Bearer {TOKEN}").parse().unwrap());
        duplicate.append(AUTHORIZATION, format!("Bearer {TOKEN}").parse().unwrap());
        assert!(matches!(
            auth().principal_from_headers(&duplicate),
            Err(AppError::Unauthorized)
        ));
    }

    #[test]
    fn bearer_token_maps_to_configured_tenant_and_ignores_forged_user_header() {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, format!("Bearer {TOKEN}").parse().unwrap());
        headers.insert("x-user-id", "999999".parse().unwrap());
        let principal = auth().principal_from_headers(&headers).unwrap();
        assert_eq!(principal.user_id, 73);
        assert_eq!(principal.device_id, None);
    }

    #[test]
    fn device_scoped_principal_cannot_impersonate_another_device() {
        let own = Uuid::now_v7();
        let other = Uuid::now_v7();
        let device_principal = AuthenticatedPrincipal {
            user_id: 73,
            device_id: Some(own),
        };
        assert!(ensure_principal_device(device_principal, own).is_ok());
        assert!(matches!(
            ensure_principal_device(device_principal, other),
            Err(AppError::Unauthorized)
        ));
        let static_principal = AuthenticatedPrincipal {
            user_id: 73,
            device_id: None,
        };
        assert!(ensure_principal_device(static_principal, other).is_ok());
    }

    #[test]
    fn rejects_weak_server_credentials_and_invalid_tenant_configuration() {
        assert!(AuthConfig::new("short", 1).is_err());
        assert!(AuthConfig::new(TOKEN, 0).is_err());
    }
}
