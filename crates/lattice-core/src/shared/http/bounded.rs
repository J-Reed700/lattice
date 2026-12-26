//! Bounded HTTP response body readers to prevent OOM / decompression-bomb DoS.

use crate::shared::error::{AppError, Result, WithCauses};
use serde::de::DeserializeOwned;

/// Default upper bound (5 MiB) for untrusted web/API response bodies read whole into memory
/// to prevent OOM and gzip/brotli decompression-bomb exhaustion.
pub const MAX_UNTRUSTED_BODY_BYTES: usize = 5 * 1024 * 1024;

/// Upper bound (64 KiB) for HTTP error response bodies buffered into memory for diagnostics.
pub const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

/// Upper bound (4 MiB) for remote model-catalog / metadata JSON payloads buffered whole into memory
/// to prevent OOM from hostile or misconfigured servers.
pub const MAX_METADATA_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Streams `response` into memory up to `max_bytes`, failing immediately once
/// the decompressed stream exceeds the cap.
pub async fn read_bytes_bounded(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if let Some(content_length) = response.content_length() {
        if content_length > max_bytes as u64 {
            return Err(AppError::Network(format!(
                "Response body too large ({content_length} bytes exceeds {max_bytes}-byte limit)"
            )));
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| {
        AppError::Network(format!("Failed to read response body: {}", WithCauses(&e)))
    })? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(AppError::Network(format!(
                "Response body exceeded {max_bytes}-byte limit"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Streams `response` up to `max_bytes` and deserializes JSON.
pub async fn read_json_bounded<T: DeserializeOwned>(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<T> {
    let bytes = read_bytes_bounded(response, max_bytes).await?;
    serde_json::from_slice(&bytes)
        .map_err(|e| AppError::Network(format!("Invalid JSON response: {e}")))
}
