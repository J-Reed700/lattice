use std::sync::Arc;

use chrono::{Duration, Utc};
use tracing::warn;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::sync::crypto::{
    constant_time_eq_str, is_valid_sha256_hex, sha256_hex, validate_bearer_token,
};
use crate::sync::events::{SyncDeltaEvent, SyncEventHub};
use crate::sync::repository::{
    ChunkPutOutcome, DEFAULT_CONFLICT_PAGE_LIMIT, DeviceCredentialRegistration, PullChangesParams,
    ResolveConflictParams, StoredChunk, SyncDeviceAuthRecord, SyncRepository,
};
use crate::sync::types::{
    AckRequest, AckResponse, ConflictCursor, ConflictResolution, DeviceResponse,
    ListConflictsResponse, PullChangesRequest, PullChangesResponse, PushChangesRequest,
    PushChangesResponse, RegisterDeviceRequest, ResolveConflictRequest, RevokeDeviceResponse,
    SyncAction, SyncStatusResponse,
};

/// Single-transaction & HTTP-payload batch ceiling for `/v1/sync/push`.
///
/// Resource & lock-duration guard: all operations in one push execute inside a
/// single PostgreSQL transaction holding the per-user `pg_advisory_xact_lock`.
/// Capping each request to 1,000 changes bounds transaction duration, lock hold
/// time, and HTTP JSON payload size; clients with larger offline queues batch
/// across consecutive idempotent push requests using `client_op_id`.
const MAX_PUSH_CHANGES: usize = 1000;

/// Single-page response ceiling for `/v1/sync/pull` and `/v1/sync/conflicts`.
///
/// HTTP payload & memory guard: clients paginate forward with `since_seq` /
/// `next_seq` and `next_cursor` until caught up, so bounding each page to 1,000
/// rows keeps HTTP response payloads and DB query buffers predictable.
const MAX_PULL_PAGE_LIMIT: i64 = 1000;

/// Maximum size of a single content-addressed encrypted chunk uploaded via
/// `PUT /v1/sync/chunks/{chunk_hash}` (16 MiB).
///
/// OOM & single-row `BYTEA` memory guard: FastCDC chunks typically target
/// 16 KiB–1 MiB; bounding individual chunks to 16 MiB prevents unbounded RAM
/// allocation on HTTP upload while imposing zero cap on total document or vault
/// size (large documents split across arbitrarily many chunks).
pub const MAX_ENCRYPTED_CHUNK_BYTES: usize = 16 * 1024 * 1024;

/// Minimum elapsed time before auth middleware issues a conditional
/// `last_seen_at` write on `sync_devices`, keeping high-concurrency `PUT`/`GET`/
/// `HEAD` chunk requests lock-free and WAL-free on the hot path.
const DEVICE_LAST_SEEN_TOUCH_INTERVAL_SECS: i64 = 60;

pub struct SyncServiceImpl {
    repository: Arc<dyn SyncRepository>,
    event_hub: Arc<SyncEventHub>,
}

impl SyncServiceImpl {
    pub fn new<R: SyncRepository + 'static>(repository: Arc<R>) -> Self {
        Self::with_event_hub(repository, Arc::new(SyncEventHub::new()))
    }

    pub fn with_event_hub<R: SyncRepository + 'static>(
        repository: Arc<R>,
        event_hub: Arc<SyncEventHub>,
    ) -> Self {
        Self {
            repository,
            event_hub,
        }
    }

    pub fn event_hub(&self) -> Arc<SyncEventHub> {
        Arc::clone(&self.event_hub)
    }

    pub async fn register_device(
        &self,
        user_id: i64,
        request: RegisterDeviceRequest,
    ) -> AppResult<DeviceResponse> {
        if request.device_name.trim().is_empty() {
            return Err(AppError::Validation(
                "device_name cannot be blank".to_string(),
            ));
        }

        let public_key = match request.public_key {
            Some(key) => {
                let trimmed = key.trim();
                if trimmed.is_empty() {
                    return Err(AppError::Validation(
                        "public_key cannot be blank when provided".to_string(),
                    ));
                }
                Some(trimmed.to_string())
            }
            None => None,
        };

        let auth = match request.device_token {
            Some(token) => {
                validate_bearer_token(&token, "device_token")?;
                Some(DeviceCredentialRegistration {
                    token_hash: sha256_hex(token.as_bytes()),
                    public_key,
                })
            }
            None => {
                if public_key.is_some() {
                    return Err(AppError::Validation(
                        "device_token is required when registering a device public_key".to_string(),
                    ));
                }
                None
            }
        };

        let device = self
            .repository
            .upsert_device_with_auth(user_id, request.device_id, request.device_name, auth)
            .await?;

        Ok(DeviceResponse {
            device_id: device.device_uuid,
            device_name: device.device_name,
            last_seen_at: device.last_seen_at,
            created_at: device.created_at,
        })
    }

    /// Validates a per-device bearer token against `sync_devices`, verifying
    /// `revoked_at IS NULL` and performing a constant-time digest comparison.
    pub async fn authenticate_device_token(
        &self,
        raw_token: &str,
    ) -> AppResult<Option<SyncDeviceAuthRecord>> {
        if validate_bearer_token(raw_token, "bearer token").is_err() {
            return Ok(None);
        }
        let candidate_hash = sha256_hex(raw_token.as_bytes());
        let Some(record) = self
            .repository
            .find_active_device_by_token_hash(&candidate_hash)
            .await?
        else {
            return Ok(None);
        };
        let token_matches = constant_time_eq_str(&record.token_hash, &candidate_hash);
        if record.revoked_at.is_some() || !token_matches {
            return Ok(None);
        }
        let stale_cutoff = Utc::now() - Duration::seconds(DEVICE_LAST_SEEN_TOUCH_INTERVAL_SECS);
        if record.last_seen_at < stale_cutoff
            && let Err(error) = self
                .repository
                .touch_sync_device_last_seen(record.device_id)
                .await
        {
            warn!(
                %error,
                device_id = %record.device_id,
                "failed to refresh stale sync_devices.last_seen_at"
            );
        }
        Ok(Some(record))
    }

    pub async fn revoke_device(
        &self,
        user_id: i64,
        device_id: Uuid,
    ) -> AppResult<RevokeDeviceResponse> {
        let revoked_at = self.repository.revoke_device(user_id, device_id).await?;
        self.event_hub.publish_revocation(user_id, device_id);
        Ok(RevokeDeviceResponse {
            device_id,
            revoked_at,
        })
    }

    pub async fn push_changes(
        &self,
        user_id: i64,
        request: PushChangesRequest,
    ) -> AppResult<PushChangesResponse> {
        if request.changes.is_empty() {
            return Err(AppError::Validation(
                "push request must contain at least one change".to_string(),
            ));
        }
        if request.changes.len() > MAX_PUSH_CHANGES {
            return Err(AppError::Validation(format!(
                "push requests are limited to {MAX_PUSH_CHANGES} changes",
            )));
        }

        for change in &request.changes {
            if change.path.trim().is_empty() {
                return Err(AppError::Validation(
                    "all change paths must be non-empty".to_string(),
                ));
            }
            if matches!(change.action, SyncAction::Update | SyncAction::Delete)
                && change.base_version.is_none()
            {
                return Err(AppError::Validation(
                    "base_version is required for update and delete changes".to_string(),
                ));
            }
            if let Some(envelope) = &change.envelope {
                if matches!(change.action, SyncAction::Delete) {
                    return Err(AppError::Validation(
                        "delete changes must not carry an encrypted envelope".to_string(),
                    ));
                }
                if change.title.is_some() || change.content.is_some() {
                    return Err(AppError::Validation(
                        "encrypted changes must not include plaintext title or content".to_string(),
                    ));
                }
                envelope.validate()?;
                // A digest of the plaintext would let the server confirm a
                // guess at it. Merges record the ciphertext digest as well.
                if let Some(hash) = &change.content_hash
                    && !constant_time_eq_str(hash, &sha256_hex(&envelope.ciphertext))
                {
                    return Err(AppError::Validation(
                        "content_hash of an encrypted change must be the SHA-256 digest of its ciphertext"
                            .to_string(),
                    ));
                }
            }
        }

        let result = self
            .repository
            .push_changes(user_id, request.device_id, request.changes)
            .await?;

        if result.newly_applied_count > 0 {
            self.event_hub.publish_delta(SyncDeltaEvent {
                user_id,
                device_id: request.device_id,
                high_watermark_seq: result.high_watermark_seq,
                op_count: result.newly_applied_count,
                conflict_id: None,
            });
        }

        Ok(PushChangesResponse {
            accepted_paths: result.accepted_paths,
            conflicts: result.conflicts,
            high_watermark_seq: result.high_watermark_seq,
        })
    }

    pub async fn pull_changes(
        &self,
        user_id: i64,
        request: PullChangesRequest,
    ) -> AppResult<PullChangesResponse> {
        let since_seq = request.since_seq.unwrap_or(0).max(0);
        let requested_limit = request.limit.unwrap_or(200);
        let limit = requested_limit.clamp(1, MAX_PULL_PAGE_LIMIT);
        let conflict_cursor = match request.conflict_cursor {
            Some(ref raw) if !raw.is_empty() => Some(ConflictCursor::decode(raw)?),
            _ => None,
        };
        let conflict_limit = request
            .conflict_limit
            .unwrap_or(DEFAULT_CONFLICT_PAGE_LIMIT)
            .clamp(1, MAX_PULL_PAGE_LIMIT);

        let batch = self
            .repository
            .pull_changes_page(PullChangesParams {
                user_id,
                device_id: request.device_id,
                since_seq,
                limit,
                conflict_cursor,
                conflict_limit,
            })
            .await?;

        Ok(PullChangesResponse {
            changes: batch.changes,
            conflicts: batch.conflicts,
            next_seq: batch.next_seq,
            next_cursor: batch.next_cursor,
        })
    }

    pub async fn list_pending_conflicts(
        &self,
        user_id: i64,
        cursor: Option<String>,
        limit: Option<i64>,
    ) -> AppResult<ListConflictsResponse> {
        let decoded_cursor = match cursor {
            Some(ref raw) if !raw.is_empty() => Some(ConflictCursor::decode(raw)?),
            _ => None,
        };
        let bounded_limit = limit
            .unwrap_or(DEFAULT_CONFLICT_PAGE_LIMIT)
            .clamp(1, MAX_PULL_PAGE_LIMIT);

        let page = self
            .repository
            .list_pending_conflicts(user_id, decoded_cursor, bounded_limit)
            .await?;

        Ok(ListConflictsResponse {
            conflicts: page.conflicts,
            next_cursor: page.next_cursor,
        })
    }

    pub async fn ack_checkpoint(
        &self,
        user_id: i64,
        request: AckRequest,
    ) -> AppResult<AckResponse> {
        let ack_seq = request.ack_seq.max(0);
        let ack = self
            .repository
            .ack_checkpoint(user_id, request.device_id, ack_seq)
            .await?;

        Ok(AckResponse {
            device_id: request.device_id,
            last_acked_seq: ack.last_acked_seq,
        })
    }

    pub async fn resolve_conflict(
        &self,
        user_id: i64,
        request: ResolveConflictRequest,
    ) -> AppResult<()> {
        if request.conflict_id <= 0 {
            return Err(AppError::Validation(
                "conflict_id must be positive".to_string(),
            ));
        }
        if matches!(request.resolution, ConflictResolution::ResolvedMerge) {
            let has_plaintext = request
                .merged_content
                .as_ref()
                .is_some_and(|value| !value.trim().is_empty());
            let has_envelope = request.merged_envelope.is_some();
            if has_plaintext && has_envelope {
                return Err(AppError::Validation(
                    "merged_content and merged_envelope are mutually exclusive".to_string(),
                ));
            }
            if !has_plaintext && !has_envelope {
                return Err(AppError::Validation(
                    "merged_content or merged_envelope is required for resolved_merge".to_string(),
                ));
            }
            if let Some(envelope) = &request.merged_envelope {
                envelope.validate()?;
            }
        } else if request.merged_envelope.is_some() {
            return Err(AppError::Validation(
                "merged_envelope is only valid for resolved_merge".to_string(),
            ));
        }

        // Device membership is verified atomically inside the repository's
        // transaction (`get_device_tx`), avoiding a redundant pre-check round-trip.
        let committed_seq = self
            .repository
            .resolve_conflict_with_params(ResolveConflictParams {
                user_id,
                device_id: request.device_id,
                conflict_id: request.conflict_id,
                resolution: request.resolution,
                merged_content: request.merged_content,
                merged_envelope: request.merged_envelope,
                head_version: request.head_version,
            })
            .await?;

        if let Some(seq) = committed_seq {
            self.event_hub.publish_delta(SyncDeltaEvent {
                user_id,
                device_id: request.device_id,
                high_watermark_seq: seq,
                op_count: 1,
                conflict_id: Some(request.conflict_id),
            });
        }

        Ok(())
    }

    pub async fn get_status(&self, user_id: i64, device_id: Uuid) -> AppResult<SyncStatusResponse> {
        self.repository.get_status(user_id, device_id).await
    }

    pub async fn get_high_watermark(&self, user_id: i64) -> AppResult<i64> {
        self.repository.get_high_watermark(user_id).await
    }

    pub async fn put_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
        ciphertext: Vec<u8>,
    ) -> AppResult<ChunkPutOutcome> {
        if !is_valid_sha256_hex(chunk_hash) {
            return Err(AppError::Validation(
                "chunk_hash must be a 64-character lowercase SHA-256 hex digest".to_string(),
            ));
        }
        if ciphertext.is_empty() {
            return Err(AppError::Validation(
                "encrypted chunk body must not be empty".to_string(),
            ));
        }
        if ciphertext.len() > MAX_ENCRYPTED_CHUNK_BYTES {
            return Err(AppError::Validation(format!(
                "encrypted chunk exceeds maximum size of {MAX_ENCRYPTED_CHUNK_BYTES} bytes",
            )));
        }
        let actual_hash = sha256_hex(&ciphertext);
        if !constant_time_eq_str(&actual_hash, chunk_hash) {
            return Err(AppError::Validation(
                "chunk_hash does not match SHA-256 digest of uploaded ciphertext".to_string(),
            ));
        }

        self.repository
            .put_encrypted_chunk(user_id, chunk_hash, ciphertext)
            .await
    }

    pub async fn get_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<StoredChunk> {
        if !is_valid_sha256_hex(chunk_hash) {
            return Err(AppError::Validation(
                "chunk_hash must be a 64-character lowercase SHA-256 hex digest".to_string(),
            ));
        }
        self.repository
            .get_encrypted_chunk(user_id, chunk_hash)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("chunk not found: {chunk_hash}")))
    }

    pub async fn head_encrypted_chunk(&self, user_id: i64, chunk_hash: &str) -> AppResult<usize> {
        if !is_valid_sha256_hex(chunk_hash) {
            return Err(AppError::Validation(
                "chunk_hash must be a 64-character lowercase SHA-256 hex digest".to_string(),
            ));
        }
        self.repository
            .head_encrypted_chunk(user_id, chunk_hash)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("chunk not found: {chunk_hash}")))
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
