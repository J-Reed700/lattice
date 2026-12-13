//! Specta-compatible IPC DTOs for the E2EE sync Tauri plugin.

use serde::{Deserialize, Serialize};

use super::service::SyncStatusSnapshot;
use super::types::{ConflictResolution, ConflictStatus, SyncConflictRecord, SyncRunSummary};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfigureRequestDto {
    pub server_url: String,
    pub device_name: String,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncGetStatusRequestDto {
    #[serde(default)]
    pub query_remote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusDto {
    pub configured: bool,
    pub registered: bool,
    pub server_url: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub has_bearer_token: bool,
    pub has_passphrase: bool,
    pub registered_at: Option<String>,
    pub last_synced_at: Option<String>,
    pub last_acked_seq: i64,
    pub server_high_watermark_seq: i64,
    pub pending_outbox_count: i64,
    pub pending_conflicts_count: i64,
    pub synced_documents_count: i64,
    pub last_error: Option<String>,
    pub remote_reachable: Option<bool>,
}

impl From<SyncStatusSnapshot> for SyncStatusDto {
    fn from(value: SyncStatusSnapshot) -> Self {
        Self {
            configured: value.configured,
            registered: value.registered,
            server_url: value.server_url,
            device_id: value.device_id,
            device_name: value.device_name,
            has_bearer_token: value.has_bearer_token,
            has_passphrase: value.has_passphrase,
            registered_at: value.registered_at,
            last_synced_at: value.last_synced_at,
            last_acked_seq: value.last_acked_seq,
            server_high_watermark_seq: value.server_high_watermark_seq,
            pending_outbox_count: value.pending_outbox_count,
            pending_conflicts_count: value.pending_conflicts_count,
            synced_documents_count: value.synced_documents_count,
            last_error: value.last_error,
            remote_reachable: value.remote_reachable,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncRunResultDto {
    pub pushed_count: usize,
    pub pulled_count: usize,
    pub conflicts_detected: usize,
    pub last_acked_seq: i64,
    pub server_high_watermark_seq: i64,
    pub synced_at: String,
}

impl From<SyncRunSummary> for SyncRunResultDto {
    fn from(value: SyncRunSummary) -> Self {
        Self {
            pushed_count: value.pushed_count,
            pulled_count: value.pulled_count,
            conflicts_detected: value.conflicts_detected,
            last_acked_seq: value.last_acked_seq,
            server_high_watermark_seq: value.server_high_watermark_seq,
            synced_at: value.synced_at,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictStatusDto {
    Pending,
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl From<ConflictStatus> for SyncConflictStatusDto {
    fn from(value: ConflictStatus) -> Self {
        match value {
            ConflictStatus::Pending => Self::Pending,
            ConflictStatus::ResolvedLocal => Self::ResolvedLocal,
            ConflictStatus::ResolvedRemote => Self::ResolvedRemote,
            ConflictStatus::ResolvedMerge => Self::ResolvedMerge,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictResolutionDto {
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl From<SyncConflictResolutionDto> for ConflictResolution {
    fn from(value: SyncConflictResolutionDto) -> Self {
        match value {
            SyncConflictResolutionDto::ResolvedLocal => Self::ResolvedLocal,
            SyncConflictResolutionDto::ResolvedRemote => Self::ResolvedRemote,
            SyncConflictResolutionDto::ResolvedMerge => Self::ResolvedMerge,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflictDto {
    pub id: i64,
    pub path: String,
    pub server_version: Option<i64>,
    pub incoming_base_version: Option<i64>,
    pub status: SyncConflictStatusDto,
    pub local_title: Option<String>,
    pub local_content: Option<String>,
    pub remote_title: Option<String>,
    pub remote_content: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

impl From<SyncConflictRecord> for SyncConflictDto {
    fn from(value: SyncConflictRecord) -> Self {
        Self {
            id: value.id,
            path: value.path,
            server_version: value.server_version,
            incoming_base_version: value.incoming_base_version,
            status: value.status.into(),
            local_title: value.local_title,
            local_content: value.local_content,
            remote_title: value.remote_title,
            remote_content: value.remote_content,
            created_at: value.created_at,
            resolved_at: value.resolved_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncListConflictsRequestDto {
    #[serde(default)]
    pub include_resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncResolveConflictRequestDto {
    pub conflict_id: i64,
    pub resolution: SyncConflictResolutionDto,
    #[serde(default)]
    pub merged_title: Option<String>,
    #[serde(default)]
    pub merged_content: Option<String>,
}
