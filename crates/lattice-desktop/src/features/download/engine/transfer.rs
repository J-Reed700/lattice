//! The HTTP transfer: ranged requests, retries, resume, and the checksum check.
use super::{
    may_forward_authorization, parse_content_range, resolve_redirect_location, DownloadEngine,
    DownloadResult, HttpDownloadEngine, ProgressCallback, MAX_REDIRECTS,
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

enum TransferAttemptError {
    Download(DownloadError),
    EtagChanged,
    RangeNotSatisfiable,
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
        let mut expected_etag: Option<String> = None;
        let mut last_error = None;
        let mut re_resolve_attempts: u32 = 0;
        let mut restarted_after_416 = false;

        for attempt in 0..MAX_RETRIES {
            if attempt > 0 {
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
                    expected_total_bytes,
                    &mut expected_etag,
                )
                .await
            {
                Ok(result) => return Ok(result),
                Err(TransferAttemptError::EtagChanged) => {
                    warn!(
                        url = %current_url,
                        "Remote file ETag changed during partial resume; restarting from byte 0"
                    );
                    let _ = tokio::fs::remove_file(destination).await;
                    resume_from = None;
                    expected_etag = None;
                    last_error = Some(DownloadError::ValidationFailed(
                        "Remote file changed during download".to_string(),
                    ));
                }
                Err(TransferAttemptError::RangeNotSatisfiable) => {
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
                    expected_etag = None;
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
                        re_resolve_attempts += 1;
                        warn!(
                            source_url = %source_url,
                            stale_url = %current_url,
                            re_resolve_attempt = re_resolve_attempts,
                            "Redirected download URL rejected with 401/403; re-resolving source URL"
                        );
                        if destination.exists() {
                            if let Ok(metadata) = tokio::fs::metadata(destination).await {
                                resume_from = Some(metadata.len());
                            }
                        }
                        let (_, fresh_url) =
                            self.get_file_size(source_url, source_auth_token).await?;
                        current_url = fresh_url;
                        last_error = Some(e);
                    } else if Self::is_retryable_error(&e) {
                        last_error = Some(e);

                        if destination.exists() {
                            if let Ok(metadata) = tokio::fs::metadata(destination).await {
                                resume_from = Some(metadata.len());
                                debug!(
                                    bytes_downloaded = metadata.len(),
                                    "Will resume from last byte on retry"
                                );
                            }
                        }
                    } else {
                        return Err(e);
                    }
                }
            }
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
        let mut expected_etag = None;
        self.download_impl_with_etag(
            url,
            destination,
            resume_from,
            progress_callback,
            auth_token,
            expected_total_bytes,
            &mut expected_etag,
        )
        .await
        .map_err(|err| match err {
            TransferAttemptError::Download(e) => e,
            TransferAttemptError::EtagChanged => {
                DownloadError::ValidationFailed("Remote file changed during download".to_string())
            }
            TransferAttemptError::RangeNotSatisfiable => DownloadError::HttpError {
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
        expected_total_bytes: Option<u64>,
        expected_etag: &mut Option<String>,
    ) -> Result<DownloadResult, TransferAttemptError> {
        let start_time = Instant::now();

        info!(url = %url, "Starting download");

        if let (Some(offset), Some(total)) = (resume_from, expected_total_bytes) {
            if total > 0 && offset == total {
                return self
                    .complete_from_local_file(url, destination, total, progress_callback.as_ref())
                    .await
                    .map_err(Into::into);
            }
        }

        let response = self
            .send_request_with_range(url, resume_from, auth_token, expected_etag.as_deref())
            .await?;

        let status = response.status();
        debug!(
            status = %status,
            content_length = ?response.content_length(),
            headers = ?response.headers(),
            "Received HTTP response"
        );

        if status == StatusCode::RANGE_NOT_SATISFIABLE && resume_from.is_some() {
            return Err(TransferAttemptError::RangeNotSatisfiable);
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
        if status == StatusCode::PARTIAL_CONTENT {
            if let (Some(expected), Some(actual)) =
                (expected_etag.as_deref(), response_etag.as_deref())
            {
                if expected != actual {
                    return Err(TransferAttemptError::EtagChanged);
                }
            }
        }
        if expected_etag.is_none() || status != StatusCode::PARTIAL_CONTENT {
            *expected_etag = response_etag;
        }

        // Use expected_total_bytes from HEAD request instead of response Content-Length
        // This ensures we get the correct size after following redirects
        let total_bytes = expected_total_bytes;
        let content_range_start =
            parse_content_range(response.headers()).map(|(start, _, _)| start);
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
