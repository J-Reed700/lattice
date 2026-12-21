//! Specta-exported DTOs for the Memory Hub proposal review queue UI.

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
    /// For `"revise"`: target memory item ID.
    pub target_memory_id: Option<String>,
    /// Current statement (`conversation_memory_items.label`) of the target memory item for `"revise"`, when it exists.
    pub target_memory_statement: Option<String>,
    /// Statement text for `"remember"` or `"correct"`.
    pub statement: Option<String>,
    /// Optional reason provided for `"revise"`.
    pub reason: Option<String>,
    /// Fact kind (e.g. `"user_fact"`, `"preference"`, `"constraint"`, `"goal"`, `"decision"`, `"open_question"`).
    pub kind: Option<String>,
    /// `"personal"` or `"space"`.
    pub scope: Option<String>,
    /// Space/vault ID when `scope == "space"`.
    pub vault_id: Option<String>,
    /// Human-readable space name when `scope == "space"` and the space exists.
    pub vault_name: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    /// Compact evidence reference strings (`"doc:..."`, `"passage:..."`, `"memory:..."`).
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
    /// Final state: `"accepted"` or `"rejected"`.
    pub state: String,
    /// `true` when the proposal had already been decided before this call.
    pub already_decided: bool,
    /// Created or updated memory item ID when accepted.
    pub memory_id: Option<String>,
}
