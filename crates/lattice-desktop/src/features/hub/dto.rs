//! Specta-exported DTOs for the Memory Hub Control Plane (`plugin:hub`).

use serde::{Deserialize, Serialize};

/// A memory proposal queued for owner review (returned by `hub_list_proposals`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubProposalDto {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub operation_id: String,
    /// `"remember"` or `"revise"`.
    pub proposal_kind: String,
    /// For `"revise"`: `"correct"`, `"forget"`, or `"verify"`.
    pub revise_action: Option<String>,
    pub target_memory_id: Option<String>,
    pub target_memory_statement: Option<String>,
    pub statement: Option<String>,
    pub reason: Option<String>,
    pub kind: Option<String>,
    /// `"personal"` or `"space"`.
    pub scope: Option<String>,
    pub vault_id: Option<String>,
    pub vault_name: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub evidence_refs: Vec<String>,
    /// Server-resolved evidence trust: `"owner"`, `"client"`, or `"untrusted"`.
    pub evidence_trust: String,
    /// Provenance trust of the submitting client/source: `"owner"`, `"client"`, or `"untrusted"`.
    pub provenance_trust: String,
    /// `"pending"`, `"accepted"`, or `"rejected"`.
    pub state: String,
    pub origin_instance: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
}

/// Paginated page of hub proposals returned by `hub_list_proposals`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubProposalPageDto {
    pub items: Vec<HubProposalDto>,
    pub next_cursor: Option<String>,
    /// Total number of `pending` proposals across all pages (`u32` so Specta emits `number`).
    pub total_pending: u32,
}

/// Outcome returned by `hub_accept_proposal` and `hub_reject_proposal`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubProposalDecisionDto {
    pub proposal_id: String,
    pub state: String,
    pub already_decided: bool,
    pub memory_id: Option<String>,
}

/// Outcome returned by `hub_accept_owner_proposals`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubBulkAcceptProposalsDto {
    pub accepted_count: u32,
    pub skipped_count: u32,
}

/// Serializable representation of a [`lattice_hub::domain::Grant`].
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubGrantDto {
    /// `"all"` or `"only"`
    pub read_vaults_mode: String,
    pub read_vault_ids: Vec<String>,
    /// `null` (write-only), `"public"`, `"personal"`, or `"sensitive"`.
    /// `"restricted"` is ungrantable by design.
    pub read_ceiling: Option<String>,
    pub include_personal_memory: bool,
    /// `"all"` or `"only"`
    pub write_vaults_mode: String,
    pub write_vault_ids: Vec<String>,
    /// Subset of `["search", "read", "recall", "propose", "revise", "import", "sync"]`.
    pub capabilities: Vec<String>,
    pub auto_accept_pool_memory: bool,
}

/// Non-secret client summary returned by `hub_list_clients`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubClientDto {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub grant: HubGrantDto,
}

/// Request to register a new MCP / Spoke client.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubCreateClientRequestDto {
    pub name: String,
    /// Optional preset (`"owner"`, `"builder"`, `"spoke"`, `"spoke-sync"`). Ignored
    /// when `grant` is provided.
    pub preset: Option<String>,
    pub grant: Option<HubGrantDto>,
}

/// One-time client creation / token rotation response. Plaintext `token` is
/// never stored and cannot be retrieved again after this call.
#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubClientTokenResultDto {
    pub client_id: String,
    pub name: String,
    pub token: String,
    pub mcp_endpoint: String,
}

impl std::fmt::Debug for HubClientTokenResultDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubClientTokenResultDto")
            .field("client_id", &self.client_id)
            .field("name", &self.name)
            .field("token", &"<redacted>")
            .field("mcp_endpoint", &self.mcp_endpoint)
            .finish()
    }
}

/// Per-vault read/write verdict computed by `lattice_hub::Policy::evaluate_vault_matrix`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubVaultAccessVerdictDto {
    pub vault_id: String,
    pub name: String,
    pub sensitivity: String,
    pub can_read: bool,
    pub can_write: bool,
    pub read_block_reason: Option<String>,
    pub write_block_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubAccessMatrixPreviewDto {
    pub vaults: Vec<HubVaultAccessVerdictDto>,
    pub unfiled_can_read: bool,
    pub unfiled_block_reason: Option<String>,
    pub default_vault_sensitivity: String,
}

/// Per-client visibility of one memory item (`Policy::evaluate_memory_visibility`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubClientMemoryVisibilityDto {
    pub client_id: String,
    pub client_name: String,
    /// The client can recall the memory over MCP.
    pub can_read: bool,
    /// The client can copy the memory through the sync feed.
    pub can_sync: bool,
    /// Set only when both are false.
    pub block_reason: Option<String>,
}

/// Space/vault row for Vaults & Sensitivity management.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubVaultDto {
    pub space_id: String,
    pub name: String,
    pub icon: Option<String>,
    pub accent_color: Option<String>,
    pub sensitivity: String,
    pub document_count: u32,
    pub memory_count: u32,
    pub auto_push_enabled: bool,
    /// Archived in the app. Clients are still served it.
    pub is_archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubVaultsOverviewDto {
    pub default_vault_sensitivity: String,
    pub vaults: Vec<HubVaultDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubClientRefDto {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubSensitivityImpactDto {
    pub space_id: String,
    pub current_sensitivity: String,
    pub next_sensitivity: String,
    pub gaining_read: Vec<HubClientRefDto>,
    pub losing_read: Vec<HubClientRefDto>,
}

/// Persisted + live status of the optional in-app Memory Hub HTTP host.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubHostStatusDto {
    /// `"stopped"`, `"running"`, or `"failed"`.
    pub state: String,
    pub bound_addr: Option<String>,
    pub started_at: Option<String>,
    pub error: Option<String>,
    pub enabled: bool,
    pub auto_start: bool,
    pub configured_bind_addr: String,
    pub allow_hosts: Vec<String>,
    pub allow_origins: Vec<String>,
    pub default_vault_sensitivity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubSaveHostConfigRequestDto {
    pub enabled: bool,
    pub auto_start: bool,
    pub bind_addr: String,
    pub allow_hosts: Vec<String>,
    pub allow_origins: Vec<String>,
    pub default_vault_sensitivity: String,
}

/// Spoke configuration & pull-sync status (never exposes raw token).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubPullSyncStatusDto {
    pub state: String,
    pub hub_url: Option<String>,
    pub docs_complete: bool,
    pub memories_complete: bool,
    pub disconnect_on_complete: bool,
    pub docs_synced: u64,
    pub docs_deduped: u64,
    pub memories_synced: u64,
    pub memories_deduped: u64,
    pub last_error: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubSpokeStatusDto {
    /// `"hub"` or `"spoke"`.
    pub role: String,
    pub hub_url: Option<String>,
    pub has_credential: bool,
    /// `"off"` or `"propose_to_hub"`.
    pub memory_forwarding: String,
    pub pull_sync: HubPullSyncStatusDto,
}

#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubSaveSpokeConfigRequestDto {
    /// `"hub"` or `"spoke"`.
    pub role: String,
    pub hub_url: Option<String>,
    /// Optional new bearer token; stored securely outside SQLite when supplied.
    pub token: Option<String>,
    /// `"off"` or `"propose_to_hub"`.
    pub memory_forwarding: String,
}

impl std::fmt::Debug for HubSaveSpokeConfigRequestDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubSaveSpokeConfigRequestDto")
            .field("role", &self.role)
            .field("hub_url", &self.hub_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("memory_forwarding", &self.memory_forwarding)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubConnectionTestResultDto {
    pub reachable: bool,
    pub authenticated: bool,
    pub tools: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubAuditQueryDto {
    pub client_id: Option<String>,
    pub operation: Option<String>,
    /// `"all"`, `"ok"`, `"denied"`, or `"error"`.
    pub outcome_class: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubAuditEntryDto {
    pub id: i64,
    pub at: String,
    pub client_id: String,
    pub client_name: Option<String>,
    pub operation: String,
    pub outcome: String,
    pub result_count: u32,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubAuditPageDto {
    pub entries: Vec<HubAuditEntryDto>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubDocumentProvenanceDto {
    pub document_id: String,
    pub instance_id: String,
    pub client_id: Option<String>,
    pub client_name: Option<String>,
    pub trust: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HubStagingStatusDto {
    pub blob_count: u32,
    pub total_bytes: u64,
    pub oldest_uploaded_at: Option<String>,
}
