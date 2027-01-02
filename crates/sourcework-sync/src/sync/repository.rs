use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::AppResult;
use crate::sync::types::{
    ChangeSummary, ConflictCursor, ConflictInfo, ConflictResolution, E2eeEnvelope, PushChange,
    SyncStatusResponse,
};

/// Default page size for pending conflict listings when callers omit a limit.
pub const DEFAULT_CONFLICT_PAGE_LIMIT: i64 = 200;

#[derive(Debug, Clone)]
pub struct DeviceRecord {
    pub id: i64,
    pub user_id: i64,
    pub device_uuid: Uuid,
    pub device_name: String,
    pub last_seen_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Hashed per-device credential payload persisted in `sync_devices`.
#[derive(Debug, Clone)]
pub struct DeviceCredentialRegistration {
    pub token_hash: String,
    pub public_key: Option<String>,
}

/// Active per-device authentication record retrieved from `sync_devices`.
#[derive(Debug, Clone)]
pub struct SyncDeviceAuthRecord {
    pub device_id: Uuid,
    pub user_id: i64,
    pub token_hash: String,
    pub public_key: Option<String>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

/// Content-addressed encrypted chunk payload retrieved from `encrypted_chunks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChunk {
    pub chunk_hash: String,
    pub ciphertext: Vec<u8>,
    pub byte_len: usize,
}

/// Result of an idempotent `PUT /v1/sync/chunks/{chunk_hash}` operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkPutOutcome {
    pub chunk_hash: String,
    pub byte_len: usize,
    pub created: bool,
}

#[derive(Debug, Clone)]
pub struct PendingConflictsPage {
    pub conflicts: Vec<ConflictInfo>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PullChangesParams {
    pub user_id: i64,
    pub device_id: Uuid,
    pub since_seq: i64,
    pub limit: i64,
    pub conflict_cursor: Option<ConflictCursor>,
    pub conflict_limit: i64,
}

#[derive(Debug, Clone)]
pub struct ResolveConflictParams {
    pub user_id: i64,
    pub device_id: Uuid,
    pub conflict_id: i64,
    pub resolution: ConflictResolution,
    pub merged_content: Option<String>,
    pub merged_envelope: Option<E2eeEnvelope>,
    pub head_version: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct PullBatch {
    pub changes: Vec<ChangeSummary>,
    pub conflicts: Vec<ConflictInfo>,
    pub next_seq: i64,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PushBatchResult {
    pub accepted_paths: Vec<String>,
    pub conflicts: Vec<ConflictInfo>,
    pub high_watermark_seq: i64,
    /// Number of newly applied (non-replay) operations committed in this push.
    pub newly_applied_count: usize,
}

#[derive(Debug, Clone)]
pub struct AckResult {
    pub last_acked_seq: i64,
}

#[async_trait]
pub trait SyncRepository: Send + Sync {
    async fn upsert_device_with_auth(
        &self,
        user_id: i64,
        device_id: Uuid,
        device_name: String,
        auth: Option<DeviceCredentialRegistration>,
    ) -> AppResult<DeviceRecord>;

    async fn upsert_device(
        &self,
        user_id: i64,
        device_id: Uuid,
        device_name: String,
    ) -> AppResult<DeviceRecord> {
        self.upsert_device_with_auth(user_id, device_id, device_name, None)
            .await
    }

    async fn get_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DeviceRecord>;

    async fn find_active_device_by_token_hash(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<SyncDeviceAuthRecord>>;

    async fn touch_sync_device_last_seen(&self, _device_id: Uuid) -> AppResult<()> {
        Ok(())
    }

    async fn revoke_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DateTime<Utc>>;

    async fn pull_changes_page(&self, params: PullChangesParams) -> AppResult<PullBatch>;

    async fn pull_changes(
        &self,
        user_id: i64,
        device_id: Uuid,
        since_seq: i64,
        limit: i64,
    ) -> AppResult<PullBatch> {
        self.pull_changes_page(PullChangesParams {
            user_id,
            device_id,
            since_seq,
            limit,
            conflict_cursor: None,
            conflict_limit: DEFAULT_CONFLICT_PAGE_LIMIT,
        })
        .await
    }

    async fn list_pending_conflicts(
        &self,
        user_id: i64,
        cursor: Option<ConflictCursor>,
        limit: i64,
    ) -> AppResult<PendingConflictsPage>;

    async fn push_changes(
        &self,
        user_id: i64,
        device_id: Uuid,
        changes: Vec<PushChange>,
    ) -> AppResult<PushBatchResult>;

    async fn ack_checkpoint(
        &self,
        user_id: i64,
        device_id: Uuid,
        ack_seq: i64,
    ) -> AppResult<AckResult>;

    async fn resolve_conflict_with_params(
        &self,
        params: ResolveConflictParams,
    ) -> AppResult<Option<i64>>;

    async fn resolve_conflict(
        &self,
        user_id: i64,
        device_id: Uuid,
        conflict_id: i64,
        resolution: ConflictResolution,
        merged_content: Option<String>,
        head_version: Option<i64>,
    ) -> AppResult<Option<i64>> {
        self.resolve_conflict_with_params(ResolveConflictParams {
            user_id,
            device_id,
            conflict_id,
            resolution,
            merged_content,
            merged_envelope: None,
            head_version,
        })
        .await
    }

    async fn get_status(&self, user_id: i64, device_id: Uuid) -> AppResult<SyncStatusResponse>;

    async fn get_high_watermark(&self, user_id: i64) -> AppResult<i64>;

    async fn put_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
        ciphertext: Vec<u8>,
    ) -> AppResult<ChunkPutOutcome>;

    async fn get_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<StoredChunk>>;

    async fn head_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<usize>>;
}
