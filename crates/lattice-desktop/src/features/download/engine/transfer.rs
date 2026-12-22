//! The HTTP transfer: ranged requests, retries, resume, and the checksum check.
use super::{
    may_forward_authorization, parse_content_range, parse_unsatisfied_range_total,
    resolve_redirect_location, DownloadEngine, DownloadResult, HttpDownloadEngine,
    ProgressCallback, MAX_REDIRECTS,
};
use lattice_core::domain::download::DownloadError;
use lattice_core::shared::error::WithCauses;
use reqwest::{header, Response, StatusCode};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{debug, error, info, warn};

/// What the transfer knows of the file it is fetching. Each answer from the
/// server can correct it, since the file can be replaced between two requests.
#[derive(Debug, Default)]
struct RemoteFile {
    etag: Option<String>,
    total: Option<u64>,
}

/// Why one attempt ended. The last two mean the bytes on disk are not a start of
/// the file the server has now, and carry its size when the answer gave one.
enum TransferAttemptError {
    Download(DownloadError),
    RemoteChanged { total: Option<u64> },
    RangeNotSatisfiable { total: Option<u64> },
}

impl From<DownloadError> for TransferAttemptError {
    fn from(error: DownloadError) -> Self {
        Self::Download(error)
    }
}

fn strong_etag(headers: &header::HeaderMap) -> Option<String> {
    let value = headers.get(header::ETAG)?.to_str().ok()?.trim();
    if value.is_empty() || value.starts_with("W/") || value.starts_with("w/") {
        return None;
    }
    Some(value.to_string())
}

/// How much of the file is on disk to resume from. An empty file is a fresh
/// start: there is nothing to continue.
async fn partial_length(path: &Path) -> Option<u64> {
    let length = tokio::fs::metadata(path).await.ok()?.len();
    (length > 0).then_some(length)
}

impl HttpDownloadEngine {
    async fn compute_file_sha256(&self, path: &Path) -> Result<String, DownloadError> {
        let mut file = File::open(path).await.map_err(|e| {
            DownloadError::IoError(format!(
                "Failed to open file for checksum calculation: {}",
                e
            ))
        })?;

        let mut hasher = Sha256::new();
        let buffer_len = self.chunk_size.max(256 * 1024);
        let mut buffer = vec![0u8; buffer_len];

        loop {
            let bytes_read = file.read(&mut buffer).await.map_err(|e| {
                DownloadError::IoError(format!("Failed to read file for checksum: {}", e))
            })?;

            if bytes_read == 0 {
                break;
            }

            let (consumed, _) = buffer.split_at(bytes_read);
            hasher.update(consumed);
        }

        Ok(format!("{:x}", hasher.finalize()))
    }

    /// The destination already holds every byte the server advertises (a ranged
    /// request from there would get 416), so the file is hashed and the caller's
    /// checksum path runs as it would after a real transfer.
    pub(super) async fn complete_from_local_file(
        &self,
        url: &str,
        destination: &Path,
        total_bytes: u64,
        progress_callback: Option<&ProgressCallback>,
    ) -> Result<DownloadResult, DownloadError> {
        let start_time = Instant::now();

        let metadata = tokio::fs::metadata(destination).await.map_err(|e| {
            DownloadError::IoError(format!("Failed to read local file metadata: {}", e))
        })?;
        if metadata.len() != total_bytes {
            return Err(DownloadError::ValidationFailed(format!(
                "Local file is {} bytes but the server advertises {} bytes",
                metadata.len(),
                total_bytes
            )));
        }

        let sha256_checksum = self.compute_file_sha256(destination).await?;

        if let Some(callback) = progress_callback {
            callback(total_bytes, 0.0);
        }

        info!(
            url = %url,
            destination = %destination.display(),
            bytes = total_bytes,
            "Local file already complete; skipping transfer"
        );

        Ok(DownloadResult {
            bytes_downloaded: total_bytes,
            total_bytes: Some(total_bytes),
            sha256_checksum,
            elapsed: start_time.elapsed(),
        })
    }

    #[cfg(test)]
    pub(super) async fn download_with_retry(
        &self,
        url: &str,
        destination: &PathBuf,
        initial_resume_from: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        auth_token: Option<&String>,
        expected_total_bytes: Option<u64>,
    ) -> Result<DownloadResult, DownloadError> {
        self.download_with_retry_from_source(
            url,
            url,
            destination,
            initial_resume_from,
            progress_callback,
            auth_token.map(String::as_str),
            expected_total_bytes,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn download_with_retry_from_source(
        &self,
        source_url: &str,
        initial_resolved_url: &str,
        destination: &PathBuf,
        initial_resume_from: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        source_auth_token: Option<&str>,
        expected_total_bytes: Option<u64>,
    ) -> Result<DownloadResult, DownloadError> {
        // Remote model hosts occasionally terminate long streams mid-transfer.
        // A few extra resume attempts drastically improves completion rates.
        const MAX_RETRIES: u32 = 6;
        // A signed URL can expire during a long download, so it is renewed. When
        // fresh ones are refused too, the account may not have the file.
        const MAX_RE_RESOLVE_ATTEMPTS: u32 = 2;
        const BACKOFF_DELAYS: [u64; 5] = [1, 2, 4, 8, 12];

        let mut current_url = initial_resolved_url.to_string();
        let mut resume_from = initial_resume_from;
        let mut remote = RemoteFile {
            etag: None,
            total: expected_total_bytes,
        };
        let mut last_error = None;
        let mut re_resolve_attempts: u32 = 0;
        let mut restarted_after_416 = false;
        let mut attempt: u32 = 0;
        // A renewed URL has not been tried yet, so it is, at once and without
        // using up a retry.
        let mut url_renewed = false;

        while attempt < MAX_RETRIES {
            let renewed = std::mem::take(&mut url_renewed);
            if attempt > 0 && !renewed {
                let delay_secs = BACKOFF_DELAYS
                    .get(attempt as usize - 1)
                    .copied()
                    .unwrap_or(4);
                info!(
                    attempt = attempt + 1,
                    max_retries = MAX_RETRIES,
                    delay_secs = delay_secs,
                    resume_from = ?resume_from,
                    "Retrying download after transient error"
                );
                tokio::time::sleep(Duration::from_secs(delay_secs)).await;
            }

            let attempt_auth_token = source_auth_token
                .filter(|_| may_forward_authorization(source_url, &current_url))
                .map(str::to_owned);

            match self
                .download_impl_with_etag(
                    &current_url,
                    destination,
                    resume_from,
                    progress_callback.clone(),
                    attempt_auth_token.as_ref(),
                    &mut remote,
                )
                .await
            {
                Ok(result) => return Ok(result),
                Err(TransferAttemptError::RemoteChanged { total }) => {
                    warn!(
                        url = %current_url,
                        "Remote file changed during partial resume; restarting from byte 0"
                    );
                    let _ = tokio::fs::remove_file(destination).await;
                    resume_from = None;
                    remote = RemoteFile { etag: None, total };
                    last_error = Some(DownloadError::ValidationFailed(
                        "Remote file changed during download".to_string(),
                    ));
                }
                Err(TransferAttemptError::RangeNotSatisfiable { total }) => {
                    let err = DownloadError::HttpError {
                        status: StatusCode::RANGE_NOT_SATISFIABLE.as_u16(),
                        message: "Range not satisfiable (416)".to_string(),
                    };
                    if restarted_after_416 {
                        return Err(err);
                    }
                    restarted_after_416 = true;
                    warn!(
                        url = %current_url,
                        resume_from = ?resume_from,
                        "Server returned HTTP 416 Range Not Satisfiable; deleting partial file and restarting from byte 0"
                    );
                    let _ = tokio::fs::remove_file(destination).await;
                    resume_from = None;
                    remote = RemoteFile { etag: None, total };
                    last_error = Some(err);
                }
                Err(TransferAttemptError::Download(e)) => {
                    let is_stale_redirect_auth = matches!(
                        &e,
                        DownloadError::HttpError {
                            status: 401 | 403,
                            ..
                        }
                    ) && current_url != source_url
                        && re_resolve_attempts < MAX_RE_RESOLVE_ATTEMPTS;

                    if is_stale_redirect_auth {
                        warn!(
                            source_url = %source_url,
                            stale_url = %current_url,
                            re_resolve_attempt = re_resolve_attempts + 1,
                            "Redirected download URL rejected with 401/403; re-resolving source URL"
                        );
                        resume_from = partial_length(destination).await;
                        match self.get_file_size(source_url, source_auth_token).await {
                            Ok((fresh_total, fresh_url)) => {
                                re_resolve_attempts += 1;
                                current_url = fresh_url;
                                last_error = Some(e);
                                if fresh_total.is_some() && fresh_total != remote.total {
                                    if remote.total.is_some() {
                                        warn!(
                                            source_url = %source_url,
                                            "Remote file size changed; restarting from byte 0"
                                        );
                                        let _ = tokio::fs::remove_file(destination).await;
                                        resume_from = None;
                                        remote.etag = None;
                                    }
                                    remote.total = fresh_total;
                                }
                                url_renewed = true;
                                continue;
                            }
                            // The source is unreachable for now: the next retry
                            // is refused again and asks it once more.
                            Err(error) if Self::is_retryable_error(&error) => {
                                last_error = Some(error);
                            }
                            Err(error) => return Err(error),
                        }
                    } else if Self::is_retryable_error(&e) {
                        last_error = Some(e);
                        resume_from = partial_length(destination).await;
                        debug!(?resume_from, "Will resume from last byte on retry");
                    } else {
                        return Err(e);
                    }
                }
            }
            attempt += 1;
        }

        error!(
            url = %current_url,
            attempts = MAX_RETRIES,
            "Download failed after all retry attempts"
        );

        Err(last_error.unwrap_or_else(|| {
            DownloadError::NetworkError("Download failed after retries".to_string())
        }))
    }

    async fn send_request_with_range(
        &self,
        url: &str,
        start_byte: Option<u64>,
        auth_token: Option<&String>,
        if_range_etag: Option<&str>,
    ) -> Result<Response, DownloadError> {
        let mut current_url = url.to_string();

        for hop in 0..=MAX_REDIRECTS {
            let mut request = self.no_redirect_client.get(&current_url);

            if let Some(start) = start_byte {
                request = request.header(header::RANGE, format!("bytes={}-", start));
                if let Some(etag) = if_range_etag {
                    request = request.header(header::IF_RANGE, etag);
                }
            }

            if let Some(token) = auth_token.filter(|_| may_forward_authorization(url, &current_url))
            {
                request = request.header(header::AUTHORIZATION, format!("Bearer {}", token));
            }

            let response = request.send().await.map_err(|e| {
                DownloadError::NetworkError(format!("Request failed: {}", WithCauses(&e)))
            })?;

            if response.status().is_redirection() {
                if let Some(location) = response.headers().get(header::LOCATION) {
                    if hop == MAX_REDIRECTS {
                        return Err(DownloadError::NetworkError(
                            "Too many redirects during download".to_string(),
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

            return Ok(response);
        }

        Err(DownloadError::NetworkError(
            "Download exceeded redirect limit".to_string(),
        ))
    }

    #[cfg(test)]
    pub(super) async fn download_impl(
        &self,
        url: &str,
        destination: &PathBuf,
        resume_from: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        auth_token: Option<&String>,
        expected_total_bytes: Option<u64>,
    ) -> Result<DownloadResult, DownloadError> {
        let mut remote = RemoteFile {
            etag: None,
            total: expected_total_bytes,
        };
        self.download_impl_with_etag(
            url,
            destination,
            resume_from,
            progress_callback,
            auth_token,
            &mut remote,
        )
        .await
        .map_err(|err| match err {
            TransferAttemptError::Download(e) => e,
            TransferAttemptError::RemoteChanged { .. } => {
                DownloadError::ValidationFailed("Remote file changed during download".to_string())
            }
            TransferAttemptError::RangeNotSatisfiable { .. } => DownloadError::HttpError {
                status: StatusCode::RANGE_NOT_SATISFIABLE.as_u16(),
                message: "Range not satisfiable (416)".to_string(),
            },
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_impl_with_etag(
        &self,
        url: &str,
        destination: &PathBuf,
        resume_from: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        auth_token: Option<&String>,
        remote: &mut RemoteFile,
    ) -> Result<DownloadResult, TransferAttemptError> {
        let start_time = Instant::now();

        info!(url = %url, "Starting download");

        if let (Some(offset), Some(total)) = (resume_from, remote.total) {
            if total > 0 && offset == total {
                return self
                    .complete_from_local_file(url, destination, total, progress_callback.as_ref())
                    .await
                    .map_err(Into::into);
            }
        }

        let response = self
            .send_request_with_range(url, resume_from, auth_token, remote.etag.as_deref())
            .await?;

        let status = response.status();
        debug!(
            status = %status,
            content_length = ?response.content_length(),
            headers = ?response.headers(),
            "Received HTTP response"
        );

        if status == StatusCode::RANGE_NOT_SATISFIABLE && resume_from.is_some() {
            return Err(TransferAttemptError::RangeNotSatisfiable {
                total: parse_unsatisfied_range_total(response.headers()),
            });
        }

        if !status.is_success() && status != StatusCode::PARTIAL_CONTENT {
            let status_code = status.as_u16();
            let error_message = match status {
                StatusCode::NOT_FOUND => "File not found (404)".to_string(),
                StatusCode::FORBIDDEN => "Access forbidden (403)".to_string(),
                StatusCode::UNAUTHORIZED => "Authentication required (401)".to_string(),
                StatusCode::SERVICE_UNAVAILABLE => "Service unavailable (503)".to_string(),
                StatusCode::INTERNAL_SERVER_ERROR => "Server error (500)".to_string(),
                _ => format!("HTTP error {}", status_code),
            };

            error!(
                url = %url,
                status = status_code,
                "HTTP request failed"
            );

            return Err(DownloadError::HttpError {
                status: status_code,
                message: error_message,
            }
            .into());
        }

        let response_etag = strong_etag(response.headers());
        let same_etag = remote
            .etag
            .as_deref()
            .zip(response_etag.as_deref())
            .map(|(expected, actual)| expected == actual);
        let content_range = (status == StatusCode::PARTIAL_CONTENT)
            .then(|| parse_content_range(response.headers()))
            .flatten();
        let content_range_start = content_range.map(|(start, _, _)| start);
        let range_total = content_range.and_then(|(_, _, total)| total);

        if status == StatusCode::PARTIAL_CONTENT {
            // With no ETag to compare, a different size says the same thing.
            let other_size = range_total.is_some() && range_total != remote.total;
            let changed = same_etag == Some(false)
                || (same_etag.is_none() && other_size && remote.total.is_some());
            if changed && resume_from.is_some() {
                return Err(TransferAttemptError::RemoteChanged { total: range_total });
            }
            remote.total = range_total.or(remote.total);
        } else if same_etag == Some(false) {
            // The whole file came back because it was replaced: the size known
            // before was the old one's.
            remote.total = response.content_length();
        }
        if remote.etag.is_none() || status != StatusCode::PARTIAL_CONTENT {
            remote.etag = response_etag;
        }

        // The size known before the request, unless this answer corrected it: a
        // plain Content-Length can be a redirect's or an error page's.
        let total_bytes = remote.total;
        let resume_offset = Self::resolved_resume_offset(resume_from, status, content_range_start)?;

        if resume_from.is_some() && resume_offset == 0 && status.is_success() {
            warn!(
                url = %url,
                status = %status,
                "Server ignored range resume request; restarting download from byte 0"
            );
        }

        let mut file = if resume_offset > 0 {
            OpenOptions::new()
                .write(true)
                .append(true)
                .open(destination)
                .await
                .map_err(|e| {
                    DownloadError::IoError(format!("Failed to open file for resume: {}", e))
                })?
        } else {
            if let Some(parent) = destination.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(|e| {
                    DownloadError::IoError(format!("Failed to create parent directory: {}", e))
                })?;
            }

            File::create(destination)
                .await
                .map_err(|e| DownloadError::IoError(format!("Failed to create file: {}", e)))?
        };

        let mut hasher = Sha256::new();
        let mut bytes_downloaded = resume_offset;
        let mut last_progress_update = Instant::now();
        let mut last_bytes = bytes_downloaded;

        let mut stream = response.bytes_stream();
        use futures::StreamExt;

        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result.map_err(|e| {
                DownloadError::NetworkError(format!("Stream error: {}", WithCauses(&e)))
            })?;

            file.write_all(&chunk)
                .await
                .map_err(|e| DownloadError::IoError(format!("Failed to write to file: {}", e)))?;

            hasher.update(&chunk);
            bytes_downloaded += chunk.len() as u64;

            let now = Instant::now();
            if now.duration_since(last_progress_update) >= self.progress_interval {
                let elapsed = now.duration_since(last_progress_update).as_secs_f64();
                let bytes_per_second = if elapsed > 0.0 {
                    (bytes_downloaded - last_bytes) as f64 / elapsed
                } else {
                    0.0
                };

                if let Some(ref callback) = progress_callback {
                    callback(bytes_downloaded, bytes_per_second);
                }

                last_progress_update = now;
                last_bytes = bytes_downloaded;
            }
        }

        file.sync_all()
            .await
            .map_err(|e| DownloadError::IoError(format!("Failed to sync file: {}", e)))?;

        let checksum = if resume_offset > 0 {
            // Hash the full file when resumed; stream hasher only saw the tail section.
            self.compute_file_sha256(destination).await?
        } else {
            format!("{:x}", hasher.finalize())
        };
        let elapsed = start_time.elapsed();

        if bytes_downloaded == 0 {
            error!(
                url = %url,
                destination = %destination.display(),
                "Download completed with 0 bytes"
            );
            return Err(DownloadError::ValidationFailed(
                "Download completed but no data was written (0 bytes)".to_string(),
            )
            .into());
        }

        // The body has to end where the server said the range does, which is all
        // there is to go by when it does not give the total.
        if let Some((_, last, _)) = content_range {
            let range_end = last.saturating_add(1);
            if bytes_downloaded < range_end {
                return Err(DownloadError::NetworkError(format!(
                    "Stream ended prematurely: {bytes_downloaded} of {range_end} bytes"
                ))
                .into());
            }
            if bytes_downloaded > range_end {
                return Err(DownloadError::ValidationFailed(format!(
                    "Server sent {bytes_downloaded} bytes where its Content-Range ends at {range_end}"
                ))
                .into());
            }
        }

        if let Some(expected_total) = total_bytes {
            let actual_downloaded = bytes_downloaded.saturating_sub(resume_offset);
            let expected_download = expected_total.saturating_sub(resume_offset);

            if actual_downloaded < expected_download {
                error!(
                    url = %url,
                    expected = expected_download,
                    actual = actual_downloaded,
                    "Download stream ended prematurely before expected length"
                );
                return Err(DownloadError::NetworkError(format!(
                    "Stream ended prematurely: downloaded {} bytes of expected {} bytes",
                    actual_downloaded, expected_download
                ))
                .into());
            }

            if actual_downloaded != expected_download {
                error!(
                    url = %url,
                    expected = expected_download,
                    actual = actual_downloaded,
                    "Downloaded bytes mismatch"
                );
                return Err(DownloadError::ValidationFailed(format!(
                    "Downloaded {} bytes but expected {} bytes",
                    actual_downloaded, expected_download
                ))
                .into());
            }
        }

        info!(
            url = %url,
            bytes = bytes_downloaded,
            elapsed = ?elapsed,
            checksum = %checksum,
            "Download completed successfully"
        );

        Ok(DownloadResult {
            bytes_downloaded,
            total_bytes,
            sha256_checksum: checksum,
            elapsed,
        })
    }
}
