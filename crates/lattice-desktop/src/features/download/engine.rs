use async_trait::async_trait;
use lattice_core::domain::download::DownloadError;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::fs::plainly_spelled;
use lattice_core::shared::http::reqwest_client_builder;
use reqwest::{header, Client, StatusCode};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use sysinfo::Disks;
use tracing::{debug, error, info, warn};
use url::Url;

mod transfer;

/// Minimum reasonable file size for ML model files (10 KB)
/// Content-Length below this threshold is likely a redirect/error page
const MIN_VALID_MODEL_SIZE: u64 = 10 * 1024; // 10 KB

/// Total time allowed for each request that only sizes a file. The transfer
/// itself has no total timeout so a large file can stream for hours, but a
/// server that accepts a HEAD and never answers must not hold a start call.
const SIZE_PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Redirects followed before giving up. A host answers with one or two, so a
/// chain this long is a loop; `reqwest` ends its own at the same count.
const MAX_REDIRECTS: usize = 10;

/// HTTP status codes that are typically transient and safe to retry.
const RETRYABLE_HTTP_STATUSES: [u16; 8] = [408, 409, 425, 429, 500, 502, 503, 504];

pub(super) fn resolve_redirect_location(
    request_url: &str,
    location: &str,
) -> Result<String, DownloadError> {
    let base =
        Url::parse(request_url).map_err(|error| DownloadError::InvalidUrl(error.to_string()))?;
    base.join(location)
        .map(|url| url.to_string())
        .map_err(|error| DownloadError::InvalidResponse(format!("Invalid redirect URL: {error}")))
}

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

pub(super) fn may_forward_authorization(source: &str, target: &str) -> bool {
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

/// Parses an RFC 9110 §14.4 `Content-Range: bytes <start>-<end>/<total|*>` header.
pub(super) fn parse_content_range(headers: &header::HeaderMap) -> Option<(u64, u64, Option<u64>)> {
    let value = headers.get(header::CONTENT_RANGE)?.to_str().ok()?.trim();
    let (unit, rest) = value.split_once(char::is_whitespace)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (span, total_str) = rest.trim_start().split_once('/')?;
    let (start_str, end_str) = span.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    if start > end {
        return None;
    }
    let total_str = total_str.trim();
    let total = if total_str == "*" {
        None
    } else {
        let total = total_str.parse::<u64>().ok()?;
        if end >= total {
            return None;
        }
        Some(total)
    };
    Some((start, end, total))
}

/// The file's size from the `Content-Range: bytes */<total>` header a 416 answer
/// carries (RFC 9110 §15.5.17).
fn parse_unsatisfied_range_total(headers: &header::HeaderMap) -> Option<u64> {
    let value = headers.get(header::CONTENT_RANGE)?.to_str().ok()?.trim();
    let (unit, rest) = value.split_once(char::is_whitespace)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    rest.trim().strip_prefix("*/")?.trim().parse().ok()
}

pub type ProgressCallback = Arc<dyn Fn(u64, f64) + Send + Sync>;

#[derive(Clone)]
pub struct DownloadOptions {
    pub url: String,
    pub destination: PathBuf,
    pub resume_from: Option<u64>,
    pub progress_callback: Option<ProgressCallback>,
    pub auth_token: Option<String>,
    /// The size the session already knows (from the caller or the prepare-time
    /// HEAD). It wins over the transfer-time HEAD's size, which can be absent:
    /// without it a complete `.part` would be sent `Range: bytes=<total>-`,
    /// which the server answers with a 416 that is never retried.
    pub known_total: Option<u64>,
}

#[async_trait]
pub trait DownloadEngine: Send + Sync {
    async fn download(&self, options: DownloadOptions) -> Result<DownloadResult, DownloadError>;

    async fn get_file_size(
        &self,
        url: &str,
        auth_token: Option<&str>,
    ) -> Result<(Option<u64>, String), DownloadError>;

    async fn supports_resume(&self, url: &str) -> Result<bool, DownloadError>;
}

#[derive(Debug)]
pub struct DownloadResult {
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub sha256_checksum: String,
    pub elapsed: Duration,
}

pub struct HttpDownloadEngine {
    client: Client,
    no_redirect_client: Client,
    chunk_size: usize,
    progress_interval: Duration,
}

impl HttpDownloadEngine {
    pub fn new() -> Result<Self, DownloadError> {
        // No total request timeout so very large files can stream for hours.
        let builder = reqwest_client_builder()
            .connect_timeout(Duration::from_secs(30))
            .tcp_keepalive(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::limited(10)); // Explicit redirect policy

        let client = builder.build().map_err(|e| {
            DownloadError::NetworkError(format!("Failed to create HTTP client: {}", WithCauses(&e)))
        })?;

        let no_redirect_client = reqwest_client_builder()
            .connect_timeout(Duration::from_secs(30))
            .tcp_keepalive(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                DownloadError::NetworkError(format!(
                    "Failed to create HTTP client: {}",
                    WithCauses(&e)
                ))
            })?;

        Ok(Self {
            client,
            no_redirect_client,
            chunk_size: 8192, // 8KB chunks
            // Avoid high-frequency DB/event churn during very large downloads.
            progress_interval: Duration::from_millis(500),
        })
    }

    pub fn with_chunk_size(mut self, size: usize) -> Self {
        self.chunk_size = size;
        self
    }

    pub fn with_progress_interval(mut self, interval: Duration) -> Self {
        self.progress_interval = interval;
        self
    }

    fn check_disk_space(destination: &Path, required_bytes: u64) -> Result<(), DownloadError> {
        let disks = Disks::new_with_refreshed_list();

        let dest_path = destination.parent().unwrap_or(destination);

        // Several mount points can prefix one path (`/` and
        // `/Volumes/External` on macOS). The most specific/longest mount is
        // the volume that actually owns the destination.
        let mount = owning_mount(dest_path, disks.iter().map(|disk| disk.mount_point()));
        if let Some(disk) =
            mount.and_then(|mount| disks.iter().find(|disk| disk.mount_point() == mount))
        {
            let available_bytes = disk.available_space();

            debug!(
                mount_point = %disk.mount_point().display(),
                available_bytes = available_bytes,
                required_bytes = required_bytes,
                "Checking disk space"
            );

            if available_bytes < required_bytes {
                error!(
                    available = available_bytes,
                    required = required_bytes,
                    deficit = required_bytes - available_bytes,
                    "Insufficient disk space"
                );
                return Err(DownloadError::InsufficientDiskSpace {
                    required: required_bytes,
                    available: available_bytes,
                });
            }

            return Ok(());
        }

        warn!(
            path = %dest_path.display(),
            "Could not determine disk for path, skipping space check"
        );
        Ok(())
    }

    fn is_retryable_error(error: &DownloadError) -> bool {
        match error {
            DownloadError::NetworkError(_) => true,
            DownloadError::HttpError { status, .. } => RETRYABLE_HTTP_STATUSES.contains(status),
            _ => false,
        }
    }

    fn resolved_resume_offset(
        resume_from: Option<u64>,
        status: StatusCode,
        content_range_start: Option<u64>,
    ) -> Result<u64, DownloadError> {
        match (resume_from, status) {
            (Some(offset), StatusCode::PARTIAL_CONTENT) => match content_range_start {
                Some(start) if start == offset => Ok(offset),
                Some(start) => Err(DownloadError::InvalidResponse(format!(
                    "Server returned Content-Range starting at byte {start}, expected {offset}"
                ))),
                None => Err(DownloadError::InvalidResponse(format!(
                    "Server returned 206 Partial Content without a valid Content-Range header (expected byte {offset})"
                ))),
            },
            (None, StatusCode::PARTIAL_CONTENT) => match content_range_start {
                Some(0) | None => Ok(0),
                Some(start) => Err(DownloadError::InvalidResponse(format!(
                    "Server returned unexpected 206 Partial Content starting at byte {start}"
                ))),
            },
            _ => Ok(0),
        }
    }
}

fn mount_point_specificity(path: &Path) -> usize {
    path.components().count()
}

/// The most specific mount point that `path` sits under.
fn owning_mount<'a>(path: &Path, mounts: impl IntoIterator<Item = &'a Path>) -> Option<&'a Path> {
    let path = plainly_spelled(path.to_path_buf());
    mounts
        .into_iter()
        .filter(|mount| path.starts_with(mount))
        .max_by_key(|mount| mount_point_specificity(mount))
}

/// Validates whether a Content-Length value from HEAD response is reliable.
///
/// Returns false if:
/// - Value is None (server didn't provide it)
/// - Value is suspiciously small (< 10KB, likely redirect HTML)
fn is_content_length_valid(content_length: Option<u64>) -> bool {
    match content_length {
        Some(size) => size >= MIN_VALID_MODEL_SIZE,
        None => false,
    }
}

#[async_trait]
impl DownloadEngine for HttpDownloadEngine {
    async fn download(&self, options: DownloadOptions) -> Result<DownloadResult, DownloadError> {
        let mut resume_from = options.resume_from;

        // Every byte is already on disk: hash it, with no request at all.
        if let (Some(total), Some(offset)) = (options.known_total, resume_from) {
            if total > 0 && offset == total {
                return self
                    .complete_from_local_file(
                        &options.url,
                        &options.destination,
                        total,
                        options.progress_callback.as_ref(),
                    )
                    .await;
            }
            if total > 0 && offset > total {
                warn!(
                    url = %options.url,
                    offset = offset,
                    total = total,
                    "Partial file exceeds expected size; restarting download from byte 0"
                );
                let _ = tokio::fs::remove_file(&options.destination).await;
                resume_from = None;
            }
        }

        let (head_total_bytes, final_url) = self
            .get_file_size(&options.url, options.auth_token.as_deref())
            .await?;
        let expected_total_bytes = options.known_total.or(head_total_bytes);

        if let (Some(total), Some(offset)) = (expected_total_bytes, resume_from) {
            if total > 0 && offset > total {
                warn!(
                    url = %options.url,
                    offset = offset,
                    total = total,
                    "Partial file exceeds remote size; restarting download from byte 0"
                );
                let _ = tokio::fs::remove_file(&options.destination).await;
                resume_from = None;
            }
        }

        if options.auth_token.is_some() && !may_forward_authorization(&options.url, &final_url) {
            warn!(
                source_url = %options.url,
                target_url = %final_url,
                "Refusing to forward download authorization to a redirect target"
            );
        }

        debug!(
            original_url = %options.url,
            final_url = %final_url,
            expected_total_bytes = ?expected_total_bytes,
            "Starting download with expected size and final URL from HEAD request"
        );

        if let Some(total_bytes) = expected_total_bytes {
            let remaining_bytes = total_bytes.saturating_sub(resume_from.unwrap_or(0));
            if remaining_bytes > 0 {
                Self::check_disk_space(&options.destination, remaining_bytes)?;
            }
        }

        self.download_with_retry_from_source(
            &options.url,
            &final_url,
            &options.destination,
            resume_from,
            options.progress_callback,
            options.auth_token.as_deref(),
            expected_total_bytes,
        )
        .await
    }

    async fn get_file_size(
        &self,
        url: &str,
        auth_token: Option<&str>,
    ) -> Result<(Option<u64>, String), DownloadError> {
        debug!(url = %url, "Getting file size via HEAD request");

        let no_redirect_client = &self.no_redirect_client;

        // Follow redirects manually so Authorization is preserved across trusted
        // HuggingFace host hops (e.g. hf.co -> huggingface.co) even when
        // `x-linked-size` is absent, and stripped on untrusted hosts.
        let mut current_url = url.to_string();
        let mut head_response = None;
        for hop in 0..=MAX_REDIRECTS {
            let mut request = no_redirect_client
                .head(&current_url)
                .timeout(SIZE_PROBE_TIMEOUT);
            if let Some(token) = auth_token.filter(|_| may_forward_authorization(url, &current_url))
            {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.map_err(|e| {
                DownloadError::NetworkError(format!("HEAD request failed: {}", WithCauses(&e)))
            })?;

            if response.status().is_redirection() {
                if let Some(size_header) = response.headers().get("x-linked-size") {
                    if let Ok(size_str) = size_header.to_str() {
                        if let Ok(size) = size_str.parse::<u64>() {
                            let final_url =
                                if let Some(location) = response.headers().get("location") {
                                    let location = location.to_str().map_err(|error| {
                                        DownloadError::InvalidResponse(format!(
                                            "Redirect Location is not valid text: {error}"
                                        ))
                                    })?;
                                    resolve_redirect_location(&current_url, location)?
                                } else {
                                    current_url.clone()
                                };

                            info!(
                                url = %url,
                                final_url = %final_url,
                                file_size = size,
                                "Found file size in HuggingFace redirect header (x-linked-size)"
                            );

                            return Ok((Some(size), final_url));
                        }
                    }
                }

                if let Some(location) = response.headers().get("location") {
                    if hop == MAX_REDIRECTS {
                        return Err(DownloadError::NetworkError(
                            "Too many redirects during HEAD probe".to_string(),
                        ));
                    }
                    let location = location.to_str().map_err(|error| {
                        DownloadError::InvalidResponse(format!(
                            "Redirect Location is not valid text: {error}"
                        ))
                    })?;
                    current_url = resolve_redirect_location(&current_url, location)?;
                    continue;
                }
            }

            head_response = Some(response);
            break;
        }

        let response = head_response.ok_or_else(|| {
            DownloadError::NetworkError("HEAD request exceeded redirect limit".to_string())
        })?;
        let status = response.status();
        let final_url = current_url;

        if !status.is_success() {
            let status_code = status.as_u16();
            let error_message = match status {
                StatusCode::NOT_FOUND => "File not found (404)".to_string(),
                StatusCode::FORBIDDEN => "Access forbidden (403)".to_string(),
                StatusCode::UNAUTHORIZED => "Authentication required (401)".to_string(),
                _ => format!("HTTP error {}", status_code),
            };

            error!(
                url = %url,
                status = status_code,
                "HEAD request failed"
            );

            return Err(DownloadError::HttpError {
                status: status_code,
                message: error_message,
            });
        }

        // Try to get content length from HEAD response
        let content_length = response
            .content_length()
            .or_else(|| {
                // HuggingFace returns file size in x-linked-size header (check this first)
                response
                    .headers()
                    .get("x-linked-size")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
            })
            .or_else(|| {
                // Fallback: parse Content-Length header manually
                response
                    .headers()
                    .get(header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
            });

        if final_url != url {
            info!(
                original_url = %url,
                final_url = %final_url,
                "HEAD request followed redirects"
            );
        }

        debug!(
            url = %url,
            final_url = %final_url,
            status = %status,
            content_length = ?content_length,
            "HEAD request completed"
        );

        if !is_content_length_valid(content_length) {
            if let Some(size) = content_length {
                warn!(
                    url = %final_url,
                    content_length = size,
                    min_valid_size = MIN_VALID_MODEL_SIZE,
                    "HEAD Content-Length is suspiciously small (likely redirect HTML), falling back to GET Range probe"
                );
            } else {
                debug!(
                    url = %final_url,
                    "HEAD request didn't return content length, trying GET with Range: bytes=0-0"
                );
            }

            debug!(url = %final_url, "Sending GET Range probe to determine file size");

            let mut range_url = final_url.clone();
            let mut range_response_opt = None;
            for hop in 0..=MAX_REDIRECTS {
                let mut range_request = no_redirect_client
                    .get(&range_url)
                    .header(header::RANGE, "bytes=0-0")
                    .timeout(SIZE_PROBE_TIMEOUT);
                if let Some(token) =
                    auth_token.filter(|_| may_forward_authorization(url, &range_url))
                {
                    range_request = range_request.bearer_auth(token);
                }
                let range_response = range_request.send().await.map_err(|e| {
                    error!(
                        url = %range_url,
                        error = %WithCauses(&e),
                        "Range GET request failed - connection error or timeout"
                    );
                    DownloadError::NetworkError(format!(
                        "Range GET request failed: {}",
                        WithCauses(&e)
                    ))
                })?;

                if range_response.status().is_redirection() {
                    if let Some(size_header) = range_response.headers().get("x-linked-size") {
                        if let Ok(size_str) = size_header.to_str() {
                            if let Ok(size) = size_str.parse::<u64>() {
                                let resolved = if let Some(location) =
                                    range_response.headers().get("location")
                                {
                                    let location = location.to_str().map_err(|error| {
                                        DownloadError::InvalidResponse(format!(
                                            "Redirect Location is not valid text: {error}"
                                        ))
                                    })?;
                                    resolve_redirect_location(&range_url, location)?
                                } else {
                                    range_url.clone()
                                };
                                return Ok((Some(size), resolved));
                            }
                        }
                    }
                    if let Some(location) = range_response.headers().get("location") {
                        if hop == MAX_REDIRECTS {
                            warn!(url = %final_url, "Range GET exceeded redirect limit");
                            return Ok((None, final_url));
                        }
                        let location = location.to_str().map_err(|error| {
                            DownloadError::InvalidResponse(format!(
                                "Redirect Location is not valid text: {error}"
                            ))
                        })?;
                        range_url = resolve_redirect_location(&range_url, location)?;
                        continue;
                    }
                }

                range_response_opt = Some(range_response);
                break;
            }

            let Some(range_response) = range_response_opt else {
                return Ok((None, final_url));
            };

            let range_status = range_response.status();
            let range_final_url = range_url;

            if !range_status.is_success() && range_status != StatusCode::PARTIAL_CONTENT {
                warn!(
                    url = %final_url,
                    status = %range_status,
                    "Range GET request failed, proceeding without file size"
                );
                return Ok((None, final_url));
            }

            // Try multiple methods to get file size from Range response
            let range_content_length = range_response
                .headers()
                .get("x-linked-size")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| {
                    range_response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| {
                            s.split('/')
                                .nth(1)
                                .and_then(|size_str| size_str.parse::<u64>().ok())
                        })
                })
                .or_else(|| {
                    // On 206 Partial Content, Content-Length is the 1-byte slice length
                    // (RFC 9110 §14.4), not the total file size; only fall back on 200 OK.
                    if range_status != StatusCode::OK {
                        return None;
                    }
                    range_response
                        .headers()
                        .get(header::CONTENT_LENGTH)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                });

            debug!(
                url = %final_url,
                range_final_url = %range_final_url,
                status = %range_status,
                content_length = ?range_content_length,
                headers = ?range_response.headers(),
                "Range GET request completed"
            );

            Ok((range_content_length, range_final_url))
        } else {
            info!(
                url = %final_url,
                content_length = ?content_length,
                "Using HEAD Content-Length (valid size)"
            );
            Ok((content_length, final_url))
        }
    }

    async fn supports_resume(&self, url: &str) -> Result<bool, DownloadError> {
        debug!(url = %url, "Checking resume support");

        let response = self.client.head(url).send().await.map_err(|e| {
            DownloadError::NetworkError(format!("HEAD request failed: {}", WithCauses(&e)))
        })?;

        let status = response.status();

        if !status.is_success() {
            let status_code = status.as_u16();
            error!(
                url = %url,
                status = status_code,
                "HEAD request failed while checking resume support"
            );

            return Err(DownloadError::HttpError {
                status: status_code,
                message: format!("HTTP error {}", status_code),
            });
        }

        let supports_resume = response
            .headers()
            .get(header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .map(|v| v == "bytes")
            .unwrap_or(false);

        debug!(url = %url, supports_resume = supports_resume, "Resume support check completed");

        Ok(supports_resume)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)] // Test/mock code - unwrap() is acceptable for test infrastructure
pub mod mock;

#[cfg(test)]
mod tests;
