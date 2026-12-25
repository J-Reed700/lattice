pub mod auth;
mod error;
pub mod routes;
pub mod state;

use axum::extract::{Request, State};
use axum::http::{
    Method, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, HOST},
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
        state.auth.clone(),
        auth::require_bearer,
    ));
    Router::new()
        .nest("/v1/sync", sync_routes)
        .route("/healthz", axum::routing::get(routes::health::healthz))
        .layer(
            CorsLayer::new()
                .allow_origin(state.cors_allowed_origins.clone())
                .allow_methods([Method::GET, Method::POST])
                .allow_headers([AUTHORIZATION, CONTENT_TYPE]),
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
    use super::{is_loopback_bind, is_loopback_host_header};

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
}
