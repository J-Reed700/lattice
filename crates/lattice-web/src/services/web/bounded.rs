//! A raw, bounded GET through the service's guarded client and site pacer,
//! for callers in the web feature that need bytes rather than page text —
//! the chat pictures in `images`. It adds no second client:
//! the address guard, redirect policy and per-site pacing are the ones every
//! page read goes through.

use std::future::Future;
use std::time::Instant;

use reqwest::header::{HeaderMap, AUTHORIZATION, COOKIE, LOCATION, PROXY_AUTHORIZATION};
use reqwest::{Client, StatusCode};
use url::Url;

use super::address_guard::MAX_REDIRECTS;
use super::{validate_url_resolved, SitePacer, WebService};
use lattice_core::shared::error::WithCauses;

/// One body read by [`WebService::fetch_bytes_bounded`].
/// The `Content-Type` header is deliberately not carried: callers that care
/// what the bytes are sniff them.
#[derive(Debug, Clone)]
pub struct BoundedBody {
    pub bytes: Vec<u8>,
    /// Where the request ended after redirects.
    pub final_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedFetchError {
    /// The URL or a redirect hop was not `https` when `https` was required.
    Scheme,
    /// The URL failed the scheme or address check; nothing was sent.
    Refused(String),
    /// The request or the body read failed.
    Network(String),
    /// The server answered with a non-success status.
    Status(u16),
    /// The body is larger than the caller's bound.
    TooLarge,
    /// The caller's deadline passed first.
    Deadline,
}

impl std::fmt::Display for BoundedFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scheme => f.write_str("not an https address"),
            Self::Refused(reason) => write!(f, "refused: {reason}"),
            Self::Network(reason) => write!(f, "network error: {reason}"),
            Self::Status(status) => write!(f, "HTTP {status}"),
            Self::TooLarge => f.write_str("response larger than allowed"),
            Self::Deadline => f.write_str("ran out of time"),
        }
    }
}

/// Resolves a redirect `Location` against `current` and enforces `https` when required.
pub(super) fn resolve_redirect_hop(
    current: &Url,
    location: &str,
    https_only: bool,
) -> Result<Url, BoundedFetchError> {
    let next = current
        .join(location)
        .map_err(|error| BoundedFetchError::Network(format!("invalid redirect target: {error}")))?;
    if https_only && next.scheme() != "https" {
        return Err(BoundedFetchError::Scheme);
    }
    Ok(next)
}

fn is_followed_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

pub(super) async fn fetch_bytes_bounded_with<F, Fut>(
    client: &Client,
    pacer: &SitePacer,
    url: &str,
    mut headers: HeaderMap,
    max_bytes: usize,
    deadline: Option<Instant>,
    https_only: bool,
    validate: F,
) -> Result<BoundedBody, BoundedFetchError>
where
    F: Fn(Url) -> Fut,
    Fut: Future<Output = Result<(), BoundedFetchError>>,
{
    let work = async {
        let mut current = Url::parse(url)
            .map_err(|error| BoundedFetchError::Refused(format!("Invalid URL: {error}")))?;
        if https_only && current.scheme() != "https" {
            return Err(BoundedFetchError::Scheme);
        }
        let mut hops = 0usize;
        loop {
            validate(current.clone()).await?;
            let mut response = {
                let _site_slot = pacer.acquire(current.as_str()).await;
                let mut request = client.get(current.clone()).headers(headers.clone());
                if let Some(deadline) = deadline {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(BoundedFetchError::Deadline);
                    }
                    request = request.timeout(remaining);
                }
                request
                    .send()
                    .await
                    .map_err(|error| BoundedFetchError::Network(WithCauses(&error).to_string()))?
            };
            let status = response.status();
            if is_followed_redirect(status) {
                if let Some(raw_location) = response.headers().get(LOCATION) {
                    if hops >= MAX_REDIRECTS {
                        return Err(BoundedFetchError::Network(format!(
                            "too many redirects (over {MAX_REDIRECTS})"
                        )));
                    }
                    let location = raw_location.to_str().map_err(|_| {
                        BoundedFetchError::Network("invalid redirect Location header".into())
                    })?;
                    let next = resolve_redirect_hop(&current, location, https_only)?;
                    if next.origin() != current.origin() {
                        headers.remove(AUTHORIZATION);
                        headers.remove(PROXY_AUTHORIZATION);
                        headers.remove(COOKIE);
                    }
                    current = next;
                    hops += 1;
                    continue;
                }
            }
            if !status.is_success() {
                return Err(BoundedFetchError::Status(status.as_u16()));
            }
            // Content-Length is only an early rejection hint; the loop below
            // also covers chunked and compressed bodies.
            if response
                .content_length()
                .is_some_and(|length| length > max_bytes as u64)
            {
                return Err(BoundedFetchError::TooLarge);
            }
            let final_url = current.into();
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| BoundedFetchError::Network(WithCauses(&error).to_string()))?
            {
                if bytes.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(BoundedFetchError::TooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            return Ok(BoundedBody { bytes, final_url });
        }
    };
    match deadline {
        Some(deadline) => {
            if Instant::now() >= deadline {
                return Err(BoundedFetchError::Deadline);
            }
            tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), work)
                .await
                .map_err(|_| BoundedFetchError::Deadline)?
        }
        None => work.await,
    }
}

impl WebService {
    /// GET `url` with `headers`, reading at most `max_bytes` of decoded body.
    ///
    /// `deadline` is the caller's own (a chat turn's). When given it bounds
    /// the address check, the site-slot wait, the request and the body read,
    /// and it replaces the client's default request timeout for this request,
    /// so the turn's clock is the only one involved.
    pub async fn fetch_bytes_bounded(
        &self,
        url: &str,
        headers: HeaderMap,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> Result<BoundedBody, BoundedFetchError> {
        self.fetch_bytes_bounded_inner(url, headers, max_bytes, deadline, false)
            .await
    }

    /// Same as [`Self::fetch_bytes_bounded`], except every hop (initial URL and
    /// every redirect target) must use `https` before any request is sent.
    pub async fn fetch_bytes_bounded_https(
        &self,
        url: &str,
        headers: HeaderMap,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> Result<BoundedBody, BoundedFetchError> {
        self.fetch_bytes_bounded_inner(url, headers, max_bytes, deadline, true)
            .await
    }

    async fn fetch_bytes_bounded_inner(
        &self,
        url: &str,
        headers: HeaderMap,
        max_bytes: usize,
        deadline: Option<Instant>,
        https_only: bool,
    ) -> Result<BoundedBody, BoundedFetchError> {
        fetch_bytes_bounded_with(
            &self.hop_client,
            &self.pacer,
            url,
            headers,
            max_bytes,
            deadline,
            https_only,
            |target| async move {
                validate_url_resolved(target.as_str())
                    .await
                    .map_err(|error| BoundedFetchError::Refused(error.to_string()))
            },
        )
        .await
    }
}
