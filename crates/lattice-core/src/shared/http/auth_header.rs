//! Credentials on a request: the authentication header of a remote model
//! server, and whether a redirect may keep one.

use crate::shared::error::AppError;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use url::Url;

/// Request headers carrying one authentication header. The value is marked
/// sensitive and no error echoes it.
pub fn auth_header_map(name: &str, value: &str) -> Result<HeaderMap, AppError> {
    let name = HeaderName::from_bytes(name.trim().as_bytes())
        .map_err(|_| AppError::InvalidConfig("Invalid authentication header name".into()))?;
    let mut value = HeaderValue::from_str(value.trim())
        .map_err(|_| AppError::InvalidConfig("Invalid authentication header value".into()))?;
    value.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(name, value);
    Ok(headers)
}

/// Whether `url` already carries a credential in its query, as a presigned
/// link does.
fn has_query_auth(url: &Url) -> bool {
    url.query_pairs().any(|(key, _)| {
        let key = key.to_ascii_lowercase();
        key.starts_with("x-amz-")
            || key.starts_with("x-goog-")
            || matches!(
                key.as_str(),
                "signature" | "sig" | "token" | "access_token" | "auth" | "expires"
            )
    })
}

fn is_exact_hf_hub_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "huggingface.co" || host == "hf.co"
}

/// Whether a credential sent to `source` may follow a redirect to `target`:
/// within one origin, or between the two Hugging Face hub hosts over HTTPS,
/// and never to another URL that carries its own credential in the query.
pub fn may_forward_authorization(source: &str, target: &str) -> bool {
    let (Ok(source_url), Ok(target_url)) = (Url::parse(source), Url::parse(target)) else {
        return false;
    };
    if source_url != target_url && has_query_auth(&target_url) {
        return false;
    }
    if source_url.origin() == target_url.origin() {
        return true;
    }
    if source_url.scheme() != "https" || target_url.scheme() != "https" {
        return false;
    }

    match (source_url.host_str(), target_url.host_str()) {
        (Some(source_host), Some(target_host)) => {
            is_exact_hf_hub_host(source_host)
                && is_exact_hf_hub_host(target_host)
                && source_url.port_or_known_default() == target_url.port_or_known_default()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_header_is_trimmed_and_sensitive() {
        let headers = auth_header_map("  X-Api-Key ", "  secret ").unwrap();
        let value = headers.get("x-api-key").unwrap();
        assert_eq!(value.to_str().unwrap(), "secret");
        assert!(value.is_sensitive());
        assert_eq!(headers.len(), 1);
    }

    #[test]
    fn an_invalid_name_is_refused_without_the_value() {
        let error = auth_header_map("bad header", "hunter2").unwrap_err();
        assert!(
            matches!(&error, AppError::InvalidConfig(m) if m == "Invalid authentication header name")
        );
        assert!(!format!("{error:?} {error}").contains("hunter2"));
    }

    #[test]
    fn an_invalid_value_is_refused_without_echoing_it() {
        let error = auth_header_map("X-Api-Key", "hunter2\nbreak").unwrap_err();
        assert!(
            matches!(&error, AppError::InvalidConfig(m) if m == "Invalid authentication header value")
        );
        assert!(!format!("{error:?} {error}").contains("hunter2"));
    }

    #[test]
    fn authorization_is_not_forwarded_to_untrusted_redirects() {
        // Storage/CDN/Xet subdomains and presigned query-auth URLs must NOT receive
        // Hugging Face Bearer tokens (causes HTTP 400 "Only one auth mechanism allowed").
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "https://cdn-lfs.hf.co/file"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "https://cdn-lfs-us-1.huggingface.co/file?X-Amz-Signature=abc"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "https://cas-bridge.xethub.hf.co/xet?token=abc"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "https://huggingface.co/blobs/abc?X-Amz-Signature=sig"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "https://downloads.example.com/file"
        ));
        assert!(may_forward_authorization(
            "https://huggingface.co./org/model/resolve/main/model.gguf",
            "https://hf.co/file"
        ));
        assert!(may_forward_authorization(
            "https://models.example.com/file",
            "https://models.example.com/other"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "http://cdn-lfs.hf.co/file"
        ));
        assert!(!may_forward_authorization(
            "https://huggingface.co/org/model/resolve/main/model.gguf",
            "http://hf.co/file"
        ));
    }
}
