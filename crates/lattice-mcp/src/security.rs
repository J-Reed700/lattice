//! DNS-rebinding and browser CSRF guard validating `Host` and `Origin` headers.

use std::collections::BTreeSet;
use std::net::Ipv6Addr;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use thiserror::Error;
use url::Url;

/// Errors returned when configuring [`OriginHostPolicy`].
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SecurityConfigError {
    #[error("invalid allowed host `{host}`: {reason}")]
    InvalidHost { host: String, reason: &'static str },
    #[error("invalid allowed origin `{origin}`: {reason}")]
    InvalidOrigin {
        origin: String,
        reason: &'static str,
    },
}

/// Allowlist policy for HTTP `Host` and `Origin` headers.
///
/// Defaults to loopback hosts (`localhost`, `127.0.0.1`, `[::1]`) on any port and
/// zero browser origins. Requests without an `Origin` header (CLI / stdio clients)
/// are allowed as long as `Host` is valid and allowlisted.
#[derive(Debug, Clone)]
pub struct OriginHostPolicy {
    allowed_hosts: BTreeSet<String>,
    allowed_origins: BTreeSet<String>,
}

impl Default for OriginHostPolicy {
    fn default() -> Self {
        Self::loopback()
    }
}

impl OriginHostPolicy {
    /// Creates a loopback-only policy (`localhost`, `127.0.0.1`, `[::1]`).
    pub fn loopback() -> Self {
        let mut allowed_hosts = BTreeSet::new();
        allowed_hosts.insert("localhost".to_owned());
        allowed_hosts.insert("127.0.0.1".to_owned());
        allowed_hosts.insert("[::1]".to_owned());
        Self {
            allowed_hosts,
            allowed_origins: BTreeSet::new(),
        }
    }

    /// Adds a hostname, IPv4 literal, or IPv6 literal (with or without brackets) to the
    /// allowed `Host` list (matches any valid port).
    pub fn with_host(mut self, host: &str) -> Result<Self, SecurityConfigError> {
        let normalized = normalize_allowed_host(host)?;
        self.allowed_hosts.insert(normalized);
        Ok(self)
    }

    /// Adds an explicit browser origin (e.g. `https://hub.example.com`) to the allowlist.
    pub fn with_origin(mut self, origin: &str) -> Result<Self, SecurityConfigError> {
        let normalized = normalize_allowed_origin(origin)?;
        self.allowed_origins.insert(normalized);
        Ok(self)
    }

    /// Validates `Host` (required, single value) and `Origin` (optional, single value).
    pub fn check_headers(&self, headers: &HeaderMap) -> Result<(), &'static str> {
        self.check_headers_with_origin(headers).map(|_| ())
    }

    /// Validates `Host` and optional `Origin`, returning the canonical allowlisted
    /// origin string when the request carried a permitted `Origin` header.
    fn check_headers_with_origin(
        &self,
        headers: &HeaderMap,
    ) -> Result<Option<String>, &'static str> {
        let host = validate_single_header(headers, header::HOST, "missing Host header")?;
        let parsed_host = parse_host_header(host).ok_or("invalid Host header")?;
        if !self.allowed_hosts.contains(&parsed_host) {
            return Err("Host is not allowlisted");
        }

        let mut origin_values = headers.get_all(header::ORIGIN).iter();
        if let Some(first_origin) = origin_values.next() {
            if origin_values.next().is_some() {
                return Err("multiple Origin headers are not permitted");
            }
            let raw_origin = first_origin
                .to_str()
                .map_err(|_| "invalid Origin header encoding")?;
            let normalized =
                normalize_allowed_origin(raw_origin).map_err(|_| "invalid Origin header")?;
            if !self.allowed_origins.contains(&normalized) {
                return Err("Origin is not allowlisted");
            }
            return Ok(Some(normalized));
        }

        Ok(None)
    }
}

/// Axum middleware enforcing [`OriginHostPolicy`] on every incoming request,
/// answering CORS preflight (`OPTIONS`) for explicitly allowlisted browser
/// origins before authentication runs, and attaching `Access-Control-Allow-Origin`
/// + `Vary: Origin` to responses for allowlisted origins.
pub async fn enforce_origin_host(
    State(policy): State<OriginHostPolicy>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let allowed_origin = match policy.check_headers_with_origin(request.headers()) {
        Ok(origin) => origin,
        Err(reason) => {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "forbidden",
                    "reason": reason,
                })),
            )
                .into_response();
        }
    };

    if let Some(origin) = allowed_origin {
        let Ok(origin_header) = HeaderValue::from_str(&origin) else {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "forbidden",
                    "reason": "invalid Origin header",
                })),
            )
                .into_response();
        };

        if request.method() == Method::OPTIONS {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            let headers = resp.headers_mut();
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_header);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "Authorization, Content-Type, Accept, Mcp-Session-Id, Last-Event-ID, MCP-Protocol-Version",
                ),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static("600"),
            );
            append_vary_origin(headers);
            return resp;
        }

        let mut resp = next.run(request).await;
        let headers = resp.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_header);
        append_vary_origin(headers);
        return resp;
    }

    next.run(request).await
}

fn append_vary_origin(headers: &mut HeaderMap) {
    let already_present = headers.get_all(header::VARY).iter().any(|val| {
        val.to_str().is_ok_and(|s| {
            s.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("origin"))
        })
    });
    if !already_present {
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
}

fn validate_single_header<'a>(
    headers: &'a HeaderMap,
    name: header::HeaderName,
    missing_msg: &'static str,
) -> Result<&'a str, &'static str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next().ok_or(missing_msg)?;
    if values.next().is_some() {
        return Err("duplicate Host header is not permitted");
    }
    first.to_str().map_err(|_| "invalid Host header encoding")
}

fn parse_host_header(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| {
            b.is_ascii_control() || b.is_ascii_whitespace() || b == b'/' || b == b'@' || b == b'\\'
        })
    {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('[') {
        let close = rest.find(']')?;
        let ipv6_str = rest.get(..close)?;
        let addr: Ipv6Addr = ipv6_str.parse().ok()?;
        let after = rest.get(close + 1..)?;
        if !after.is_empty() {
            let port_str = after.strip_prefix(':')?;
            parse_port(port_str)?;
        }
        return Some(format!("[{addr}]"));
    }

    let (host, port) = match trimmed.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    if host.is_empty() || host.contains(':') || host.contains('[') || host.contains(']') {
        return None;
    }
    if let Some(port_str) = port {
        parse_port(port_str)?;
    }
    Some(host.to_ascii_lowercase())
}

fn parse_port(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = raw.parse().ok()?;
    (port > 0).then_some(port)
}

fn normalize_allowed_host(raw: &str) -> Result<String, SecurityConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SecurityConfigError::InvalidHost {
            host: raw.to_owned(),
            reason: "host must not be empty",
        });
    }

    if trimmed.bytes().any(|b| {
        b.is_ascii_control()
            || b.is_ascii_whitespace()
            || b == b'/'
            || b == b'@'
            || b == b'\\'
            || b == b'?'
    }) {
        return Err(SecurityConfigError::InvalidHost {
            host: raw.to_owned(),
            reason: "must be a bare hostname or IP literal without scheme or path",
        });
    }

    // Bare IPv6 literal without brackets (e.g. `::1`).
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        let addr: Ipv6Addr = trimmed
            .parse()
            .map_err(|_| SecurityConfigError::InvalidHost {
                host: raw.to_owned(),
                reason: "invalid IPv6 literal or unexpected port",
            })?;
        return Ok(format!("[{addr}]"));
    }

    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let addr: Ipv6Addr = inner
            .parse()
            .map_err(|_| SecurityConfigError::InvalidHost {
                host: raw.to_owned(),
                reason: "invalid bracketed IPv6 literal",
            })?;
        return Ok(format!("[{addr}]"));
    }

    if trimmed.contains('[') || trimmed.contains(']') {
        return Err(SecurityConfigError::InvalidHost {
            host: raw.to_owned(),
            reason: "malformed brackets",
        });
    }

    Ok(trimmed.to_ascii_lowercase())
}

fn normalize_allowed_origin(raw: &str) -> Result<String, SecurityConfigError> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed).map_err(|_| SecurityConfigError::InvalidOrigin {
        origin: raw.to_owned(),
        reason: "must be a valid http or https origin URL",
    })?;

    match url.scheme() {
        "http" | "https" => {}
        _ => {
            return Err(SecurityConfigError::InvalidOrigin {
                origin: raw.to_owned(),
                reason: "origin scheme must be http or https",
            });
        }
    }

    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || (url.path() != "/" && !url.path().is_empty())
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(SecurityConfigError::InvalidOrigin {
            origin: raw.to_owned(),
            reason: "origin must contain only scheme, host, and optional port",
        });
    }

    Ok(url.origin().ascii_serialization())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers_with(host: Option<&str>, origin: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(h) = host {
            if let Ok(v) = HeaderValue::from_str(h) {
                headers.insert(header::HOST, v);
            }
        }
        if let Some(o) = origin {
            if let Ok(v) = HeaderValue::from_str(o) {
                headers.insert(header::ORIGIN, v);
            }
        }
        headers
    }

    #[test]
    fn loopback_hosts_accepted_on_any_port_without_origin() {
        let policy = OriginHostPolicy::loopback();
        for host in [
            "localhost",
            "localhost:7420",
            "LOCALHOST:3000",
            "127.0.0.1",
            "127.0.0.1:7420",
            "[::1]",
            "[::1]:7420",
        ] {
            assert_eq!(
                policy.check_headers(&headers_with(Some(host), None)),
                Ok(())
            );
        }
    }

    #[test]
    fn rejects_missing_or_unlisted_host() {
        let policy = OriginHostPolicy::loopback();
        assert!(policy.check_headers(&headers_with(None, None)).is_err());
        assert!(policy
            .check_headers(&headers_with(Some("evil.example"), None))
            .is_err());
        assert!(policy
            .check_headers(&headers_with(Some("127.0.0.1.evil.com:7420"), None))
            .is_err());
        assert!(policy
            .check_headers(&headers_with(Some("localhost:0"), None))
            .is_err());
        assert!(policy
            .check_headers(&headers_with(Some("user@localhost:7420"), None))
            .is_err());
    }

    #[test]
    fn rejects_unlisted_and_null_origins_and_accepts_allowlisted_origin() {
        let Ok(policy) = OriginHostPolicy::loopback()
            .with_host("hub.example.com")
            .and_then(|p| p.with_origin("https://app.example.com"))
        else {
            return;
        };

        assert!(policy
            .check_headers(&headers_with(
                Some("hub.example.com"),
                Some("https://app.example.com")
            ))
            .is_ok());
        assert!(policy
            .check_headers(&headers_with(
                Some("hub.example.com:443"),
                Some("https://APP.EXAMPLE.COM:443")
            ))
            .is_ok());
        assert!(policy
            .check_headers(&headers_with(
                Some("localhost:7420"),
                Some("http://localhost:5173")
            ))
            .is_err());
        assert!(policy
            .check_headers(&headers_with(Some("localhost:7420"), Some("null")))
            .is_err());
        assert!(policy
            .check_headers(&headers_with(
                Some("hub.example.com"),
                Some("https://evil.example.com")
            ))
            .is_err());
    }

    #[test]
    fn rejects_duplicate_host_or_origin_headers() {
        let policy = OriginHostPolicy::loopback();
        let mut headers = HeaderMap::new();
        headers.append(header::HOST, HeaderValue::from_static("localhost:7420"));
        headers.append(header::HOST, HeaderValue::from_static("evil.example"));
        assert!(policy.check_headers(&headers).is_err());
    }
}
