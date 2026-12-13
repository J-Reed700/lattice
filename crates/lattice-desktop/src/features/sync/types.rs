//! Domain types, `lattice-sync` wire contracts, and hexagonal port traits.
//!
//! Wire types mirror `crates/lattice-sync/src/sync/types.rs` field-for-field so
//! serialization matches the sync server's exact JSON contracts.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lattice_core::shared::error::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Server hard limit per `/v1/sync/push` request (matches `lattice-sync`).
pub const MAX_PUSH_BATCH_SIZE: usize = 1000;

/// Default page size for `/v1/sync/pull` pagination.
pub const DEFAULT_PULL_PAGE_SIZE: i64 = 200;

/// Safety cap on pull pagination loops during a single `sync_now` call.
pub const MAX_PULL_PAGES_PER_SYNC: usize = 500;

// ---------------------------------------------------------------------------
// Wire DTOs (exact match to crates/lattice-sync/src/sync/types.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegisterDeviceRequest {
    pub device_id: Uuid,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceResponse {
    pub device_id: Uuid,
    pub device_name: String,
    pub last_seen_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncAction {
    Create,
    Update,
    Delete,
}

impl SyncAction {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "create" => Some(Self::Create),
            "update" => Some(Self::Update),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushChange {
    pub client_op_id: Uuid,
    pub action: SyncAction,
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub content_hash: Option<String>,
    pub base_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushChangesRequest {
    pub device_id: Uuid,
    pub changes: Vec<PushChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PullChangesRequest {
    pub device_id: Uuid,
    pub since_seq: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangeSummary {
    pub seq: i64,
    pub client_op_id: Uuid,
    pub action: SyncAction,
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub content_hash: Option<String>,
    pub base_version: Option<i64>,
    pub applied_version: Option<i64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStatus {
    Pending,
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl ConflictStatus {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::ResolvedLocal => "resolved_local",
            Self::ResolvedRemote => "resolved_remote",
            Self::ResolvedMerge => "resolved_merge",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "resolved_local" => Some(Self::ResolvedLocal),
            "resolved_remote" => Some(Self::ResolvedRemote),
            "resolved_merge" => Some(Self::ResolvedMerge),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictInfo {
    pub id: i64,
    pub path: String,
    pub server_version: Option<i64>,
    pub incoming_base_version: Option<i64>,
    pub status: ConflictStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushChangesResponse {
    pub accepted_paths: Vec<String>,
    pub conflicts: Vec<ConflictInfo>,
    pub high_watermark_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PullChangesResponse {
    pub changes: Vec<ChangeSummary>,
    pub conflicts: Vec<ConflictInfo>,
    pub next_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AckRequest {
    pub device_id: Uuid,
    pub ack_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AckResponse {
    pub device_id: Uuid,
    pub last_acked_seq: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl ConflictResolution {
    pub fn as_conflict_status(self) -> ConflictStatus {
        match self {
            Self::ResolvedLocal => ConflictStatus::ResolvedLocal,
            Self::ResolvedRemote => ConflictStatus::ResolvedRemote,
            Self::ResolvedMerge => ConflictStatus::ResolvedMerge,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolveConflictRequest {
    pub device_id: Uuid,
    pub conflict_id: i64,
    pub resolution: ConflictResolution,
    pub merged_content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteSyncStatusResponse {
    pub device_id: Uuid,
    pub last_acked_seq: i64,
    pub pending_conflicts: i64,
    pub synced_documents: i64,
    pub server_high_watermark_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub status: String,
    pub db: String,
}

// ---------------------------------------------------------------------------
// Local Domain Models
// ---------------------------------------------------------------------------

/// Plaintext payload sealed inside an E2EE envelope before leaving this device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncPlaintextPayload {
    pub path: String,
    pub title: Option<String>,
    pub content: String,
    pub updated_at: DateTime<Utc>,
}

/// Non-sensitive sync configuration persisted in SQLite (`sync_config`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConfigRecord {
    pub server_url: String,
    pub device_id: Uuid,
    pub device_name: String,
    pub key_salt_b64: String,
    pub registered_at: Option<String>,
    pub last_acked_seq: i64,
    pub server_high_watermark_seq: i64,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
}

/// Locally tracked synced document head (`sync_documents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncDocumentRecord {
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub content_hash: Option<String>,
    pub version: i64,
    pub deleted: bool,
    pub updated_at: String,
}

/// Pending local operation queued in `sync_outbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxOpRecord {
    pub id: i64,
    pub client_op_id: Uuid,
    pub action: SyncAction,
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub base_version: Option<i64>,
    pub created_at: String,
}

/// Input to enqueue a local change into `sync_outbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOutboxOp {
    pub client_op_id: Uuid,
    pub action: SyncAction,
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub base_version: Option<i64>,
}

/// Local mirror of a sync conflict enriched with decrypted previews.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflictRecord {
    pub id: i64,
    pub path: String,
    pub server_version: Option<i64>,
    pub incoming_base_version: Option<i64>,
    pub status: ConflictStatus,
    pub local_title: Option<String>,
    pub local_content: Option<String>,
    pub remote_title: Option<String>,
    pub remote_content: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

/// Outcome of a single `sync_now` cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRunSummary {
    pub pushed_count: usize,
    pub pulled_count: usize,
    pub conflicts_detected: usize,
    pub last_acked_seq: i64,
    pub server_high_watermark_seq: i64,
    pub synced_at: String,
}

// ---------------------------------------------------------------------------
// Hexagonal Ports
// ---------------------------------------------------------------------------

/// Client-side E2EE envelope cipher port.
pub trait SyncCrypto: Send + Sync {
    /// Generate a fresh random base64-encoded KDF salt for a new configuration.
    fn generate_kdf_salt_b64(&self) -> String;

    /// Encrypt a plaintext document payload into an opaque AEAD envelope string
    /// bound to `payload.path` via AAD.
    fn encrypt(
        &self,
        passphrase: &str,
        kdf_salt_b64: &str,
        payload: &SyncPlaintextPayload,
    ) -> Result<String>;

    /// Decrypt and authenticate an opaque AEAD envelope string, verifying that
    /// its AAD matches `expected_path`.
    fn decrypt(
        &self,
        passphrase: &str,
        expected_path: &str,
        envelope: &str,
    ) -> Result<SyncPlaintextPayload>;

    /// Clear any cached derived keys from memory (e.g., on passphrase rotation or disconnect).
    fn clear_cache(&self);
}

/// HTTP transport port matching `crates/lattice-sync`'s routes.
#[async_trait]
pub trait SyncTransport: Send + Sync {
    async fn healthz(&self, server_url: &str) -> Result<HealthResponse>;

    async fn register_device(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &RegisterDeviceRequest,
    ) -> Result<DeviceResponse>;

    async fn push_changes(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &PushChangesRequest,
    ) -> Result<PushChangesResponse>;

    async fn pull_changes(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &PullChangesRequest,
    ) -> Result<PullChangesResponse>;

    async fn ack_checkpoint(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &AckRequest,
    ) -> Result<AckResponse>;

    async fn resolve_conflict(
        &self,
        server_url: &str,
        bearer_token: &str,
        request: &ResolveConflictRequest,
    ) -> Result<()>;

    async fn get_status(
        &self,
        server_url: &str,
        bearer_token: &str,
        device_id: Uuid,
    ) -> Result<RemoteSyncStatusResponse>;
}

/// Local SQLite persistence port for sync state, outbox, documents, and conflicts.
#[async_trait]
pub trait SyncStateStore: Send + Sync {
    async fn load_config(&self) -> Result<Option<SyncConfigRecord>>;

    async fn save_config(&self, config: &SyncConfigRecord) -> Result<()>;

    async fn mark_registered(&self, registered_at: &str) -> Result<()>;

    async fn update_sync_progress(
        &self,
        last_acked_seq: i64,
        server_high_watermark_seq: i64,
        last_synced_at: Option<&str>,
        last_error: Option<&str>,
    ) -> Result<()>;

    async fn record_error(&self, message: &str) -> Result<()>;

    async fn enqueue_outbox(&self, op: &NewOutboxOp) -> Result<OutboxOpRecord>;

    async fn list_outbox(&self, limit: usize) -> Result<Vec<OutboxOpRecord>>;

    async fn count_outbox(&self) -> Result<i64>;

    async fn delete_outbox_ids(&self, ids: &[i64]) -> Result<()>;

    async fn delete_outbox_for_path(&self, path: &str) -> Result<()>;

    async fn get_document(&self, path: &str) -> Result<Option<SyncDocumentRecord>>;

    async fn upsert_document(&self, doc: &SyncDocumentRecord) -> Result<()>;

    async fn count_synced_documents(&self) -> Result<i64>;

    /// Scan local workspace notes (`daily_notes_workspace`) and enqueue any
    /// additions, updates, or deletions that differ from `sync_documents`.
    async fn capture_workspace_note_changes(&self) -> Result<usize>;

    /// Apply a pulled or resolved `notes/<id>` change back to `daily_notes_workspace`.
    async fn apply_workspace_note_change(
        &self,
        path: &str,
        action: SyncAction,
        title: Option<&str>,
        content: Option<&str>,
    ) -> Result<()>;

    async fn upsert_conflict(&self, conflict: &SyncConflictRecord) -> Result<()>;

    async fn get_conflict(&self, conflict_id: i64) -> Result<Option<SyncConflictRecord>>;

    async fn list_conflicts(&self, include_resolved: bool) -> Result<Vec<SyncConflictRecord>>;

    async fn count_pending_conflicts(&self) -> Result<i64>;

    async fn mark_conflict_resolved(
        &self,
        conflict_id: i64,
        status: ConflictStatus,
        resolved_at: &str,
    ) -> Result<()>;

    /// Clear all sync metadata, outbox entries, tracked documents, and conflicts.
    async fn clear_all(&self) -> Result<()>;
}
