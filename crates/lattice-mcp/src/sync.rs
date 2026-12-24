//! Authenticated pull-sync endpoints (`GET /v1/sync/documents` and `GET /v1/sync/memories`).
//!
//! Exposed over HTTP rather than MCP `tools/list` so bulk sync metadata does not
//! consume LLM tool-definition context.

use std::collections::BTreeSet;

use axum::extract::{Extension, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_hub::domain::{
    Cursor, FactScope, ManifestEntry, ManifestQuery, MemorySyncEntry, MemorySyncQuery,
    MemorySyncScopeSummary, Principal, ProposalId, Provenance, Validity, VaultId, VaultSelector,
    VaultSummary, WithdrawReceipt, MAX_MANIFEST_LIMIT, MAX_MEMORY_SYNC_LIMIT,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::blobs::hub_error_response;
use crate::protocol::AppState;

/// Wire response returned by `GET /v1/sync/documents`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireManifestPage {
    pub hub_instance_id: String,
    pub items: Vec<WireManifestEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark: Option<String>,
    /// Damaged rows the hub passed over; left out of the JSON when there are
    /// none, which is also how a hub without this field reads.
    #[serde(default, skip_serializing_if = "none_omitted")]
    pub omitted: u64,
}

// Serde hands `skip_serializing_if` a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn none_omitted(omitted: &u64) -> bool {
    *omitted == 0
}

/// Wire representation of a single document entry in a pull-sync manifest page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireManifestEntry {
    pub document_id: String,
    pub sha256: String,
    pub filename: String,
    pub title: String,
    pub mime_type: Option<String>,
    pub source_url: Option<String>,
    pub size_bytes: u64,
    pub vaults: Vec<WireVaultSummary>,
    pub provenance: WireProvenance,
    pub created_at: String,
    pub updated_at: String,
}

/// Wire representation of a granted vault summary (never `restricted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireVaultSummary {
    pub id: String,
    pub name: String,
    pub sensitivity: String,
}

/// Wire representation of provenance with camelCase `observedAt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireProvenance {
    pub instance: String,
    pub client: Option<String>,
    pub trust: String,
    pub observed_at: String,
}

/// Wire response returned by `GET /v1/sync/memories`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMemorySyncPage {
    pub hub_instance_id: String,
    pub items: Vec<WireMemorySyncEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark: Option<String>,
    /// As in [`WireManifestPage::omitted`].
    #[serde(default, skip_serializing_if = "none_omitted")]
    pub omitted: u64,
    pub scope_summary: WireMemorySyncScopeSummary,
}

/// Wire summary of the caller's effective memory-sync scope for safe pruning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMemorySyncScopeSummary {
    pub include_personal_memory: bool,
    pub accessible_vaults: Vec<String>,
}

impl From<&MemorySyncScopeSummary> for WireMemorySyncScopeSummary {
    fn from(summary: &MemorySyncScopeSummary) -> Self {
        Self {
            include_personal_memory: summary.include_personal_memory,
            accessible_vaults: summary
                .accessible_vaults
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect(),
        }
    }
}

/// Wire representation of a single memory entry (including tombstones) in the sync feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMemorySyncEntry {
    pub id: String,
    pub statement: String,
    pub kind: String,
    pub scope: WireFactScope,
    pub status: String,
    pub validity: WireValidity,
    pub origin_operation_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Wire representation of [`FactScope`] with camelCase `vaultId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireFactScope {
    Personal,
    Space {
        #[serde(rename = "vaultId")]
        vault_id: String,
    },
}

/// Wire representation of temporal [`Validity`] timestamps with camelCase keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireValidity {
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
}

impl From<&VaultSummary> for WireVaultSummary {
    fn from(vault: &VaultSummary) -> Self {
        Self {
            id: vault.id.as_str().to_owned(),
            name: vault.name.clone(),
            sensitivity: vault.sensitivity.as_str().to_owned(),
        }
    }
}

impl From<&Provenance> for WireProvenance {
    fn from(prov: &Provenance) -> Self {
        Self {
            instance: prov.instance.as_str().to_owned(),
            client: prov.client.as_ref().map(|c| c.as_str().to_owned()),
            trust: prov.trust.as_str().to_owned(),
            observed_at: prov.observed_at.to_rfc3339(),
        }
    }
}

impl From<&ManifestEntry> for WireManifestEntry {
    fn from(entry: &ManifestEntry) -> Self {
        Self {
            document_id: entry.document_id.clone(),
            sha256: entry.sha256.to_hex(),
            filename: entry.filename.as_str().to_owned(),
            title: entry.title.clone(),
            mime_type: entry.mime_type.clone(),
            source_url: entry.source_url.clone(),
            size_bytes: entry.size_bytes,
            vaults: entry.vaults.iter().map(WireVaultSummary::from).collect(),
            provenance: WireProvenance::from(&entry.provenance),
            created_at: entry.created_at.to_rfc3339(),
            updated_at: entry.updated_at.to_rfc3339(),
        }
    }
}

impl From<&FactScope> for WireFactScope {
    fn from(scope: &FactScope) -> Self {
        match scope {
            FactScope::Personal => Self::Personal,
            FactScope::Space(vault) => Self::Space {
                vault_id: vault.as_str().to_owned(),
            },
        }
    }
}

impl From<&Validity> for WireValidity {
    fn from(validity: &Validity) -> Self {
        Self {
            valid_from: validity.valid_from.map(|dt| dt.to_rfc3339()),
            valid_until: validity.valid_until.map(|dt| dt.to_rfc3339()),
            verified_at: validity.verified_at.map(|dt| dt.to_rfc3339()),
        }
    }
}

impl From<&MemorySyncEntry> for WireMemorySyncEntry {
    fn from(entry: &MemorySyncEntry) -> Self {
        Self {
            id: entry.id.as_str().to_owned(),
            statement: entry.statement.clone(),
            kind: entry.kind.as_str().to_owned(),
            scope: WireFactScope::from(&entry.scope),
            status: entry.status.as_str().to_owned(),
            validity: WireValidity::from(&entry.validity),
            origin_operation_id: entry
                .origin_operation_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            created_at: entry.created_at.to_rfc3339(),
            updated_at: entry.updated_at.to_rfc3339(),
        }
    }
}

/// Handles `GET /v1/sync/documents` with deterministic keyset pagination.
///
/// Requires `Capability::Sync` (enforced by `Hub::list_documents`).
pub(crate) async fn handle_sync_documents(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    RawQuery(raw_query): RawQuery,
) -> Response {
    let query = match parse_manifest_query(raw_query.as_deref()) {
        Ok(query) => query,
        Err(message) => return invalid_query_response(message),
    };

    match state.hub.list_documents(&principal, query).await {
        Ok(page) => {
            let wire = WireManifestPage {
                hub_instance_id: state.hub.instance_id().as_str().to_owned(),
                items: page.items.iter().map(WireManifestEntry::from).collect(),
                next_cursor: page.next.map(|c| c.into_inner()),
                watermark: page.watermark.map(|c| c.into_inner()),
                omitted: page.omitted,
            };
            (StatusCode::OK, Json(wire)).into_response()
        }
        Err(err) => hub_error_response(&err, false),
    }
}

/// Handles `GET /v1/sync/memories` with explicit status tombstones and keyset pagination.
///
/// Requires `Capability::Sync` (enforced by `Hub::list_memory_sync`).
pub(crate) async fn handle_sync_memories(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    RawQuery(raw_query): RawQuery,
) -> Response {
    let query = match parse_memory_sync_query(raw_query.as_deref()) {
        Ok(query) => query,
        Err(message) => return invalid_query_response(message),
    };

    match state.hub.list_memory_sync(&principal, query).await {
        Ok(page) => {
            let wire = WireMemorySyncPage {
                hub_instance_id: state.hub.instance_id().as_str().to_owned(),
                items: page.items.iter().map(WireMemorySyncEntry::from).collect(),
                next_cursor: page.next_cursor.map(|c| c.into_inner()),
                watermark: page.watermark.map(|c| c.into_inner()),
                omitted: page.omitted,
                scope_summary: WireMemorySyncScopeSummary::from(&page.scope_summary),
            };
            (StatusCode::OK, Json(wire)).into_response()
        }
        Err(err) => hub_error_response(&err, false),
    }
}

/// Wire response returned by `DELETE /v1/proposals/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireWithdrawReceipt {
    pub proposal_id: String,
    pub state: String,
    pub withdrawn: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
}

impl From<&WithdrawReceipt> for WireWithdrawReceipt {
    fn from(receipt: &WithdrawReceipt) -> Self {
        Self {
            proposal_id: receipt.proposal_id.as_str().to_owned(),
            state: receipt.state.as_str().to_owned(),
            withdrawn: receipt.withdrawn,
            memory_id: receipt.memory_id.as_ref().map(|id| id.as_str().to_owned()),
        }
    }
}

/// Handles `DELETE /v1/proposals/{id}` so a spoke can withdraw its own pending
/// proposal when the user forgets or corrects a memory before hub review.
///
/// Requires `Capability::Propose` or `Capability::Revise` (enforced by
/// `Hub::withdraw_proposal`) and isolates strictly to proposals owned by the
/// authenticated principal.
pub(crate) async fn handle_proposal_withdraw(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(proposal_id_raw): Path<String>,
) -> Response {
    let proposal_id = match ProposalId::new(proposal_id_raw) {
        Ok(id) => id,
        Err(err) => return invalid_query_response(format!("invalid proposal id: {err}")),
    };
    match state.hub.withdraw_proposal(&principal, proposal_id).await {
        Ok(receipt) => (StatusCode::OK, Json(WireWithdrawReceipt::from(&receipt))).into_response(),
        Err(err) => hub_error_response(&err, false),
    }
}

fn invalid_query_response(message: String) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "code": "invalid_query",
            "message": message,
        })),
    )
        .into_response()
}

struct ParsedSyncParams {
    vaults: VaultSelector,
    cursor: Option<Cursor>,
    limit: Option<usize>,
}

fn parse_sync_params(
    raw_query: Option<&str>,
    max_limit: usize,
) -> Result<ParsedSyncParams, String> {
    let mut cursor: Option<Cursor> = None;
    let mut limit: Option<usize> = None;
    let mut vaults = BTreeSet::new();

    if let Some(qs) = raw_query {
        if !qs.is_empty() {
            for (key, value) in url::form_urlencoded::parse(qs.as_bytes()) {
                match key.as_ref() {
                    "cursor" => {
                        if cursor.is_some() {
                            return Err("duplicate query parameter `cursor`".to_owned());
                        }
                        let parsed = Cursor::new(value.into_owned())
                            .map_err(|err| format!("invalid cursor: {err}"))?;
                        cursor = Some(parsed);
                    }
                    "limit" => {
                        if limit.is_some() {
                            return Err("duplicate query parameter `limit`".to_owned());
                        }
                        let parsed: usize = value
                            .parse()
                            .map_err(|_| "invalid limit: expected positive integer".to_owned())?;
                        if parsed == 0 || parsed > max_limit {
                            return Err(format!(
                                "invalid limit: must be between 1 and {max_limit}"
                            ));
                        }
                        limit = Some(parsed);
                    }
                    "vault" => {
                        let id = VaultId::new(value.into_owned())
                            .map_err(|err| format!("invalid vault: {err}"))?;
                        vaults.insert(id);
                    }
                    other => {
                        return Err(format!("unknown query parameter `{other}`"));
                    }
                }
            }
        }
    }

    let selector = if vaults.is_empty() {
        VaultSelector::all()
    } else {
        VaultSelector::Only(vaults)
    };

    Ok(ParsedSyncParams {
        vaults: selector,
        cursor,
        limit,
    })
}

fn parse_manifest_query(raw_query: Option<&str>) -> Result<ManifestQuery, String> {
    let parsed = parse_sync_params(raw_query, MAX_MANIFEST_LIMIT)?;
    let mut query = ManifestQuery::new(parsed.vaults);
    if let Some(c) = parsed.cursor {
        query = query.with_cursor(c);
    }
    if let Some(l) = parsed.limit {
        query = query.with_limit(l);
    }
    query.validate().map_err(|err| err.to_string())?;
    Ok(query)
}

fn parse_memory_sync_query(raw_query: Option<&str>) -> Result<MemorySyncQuery, String> {
    let parsed = parse_sync_params(raw_query, MAX_MEMORY_SYNC_LIMIT)?;
    let mut query = MemorySyncQuery::new(parsed.vaults);
    if let Some(c) = parsed.cursor {
        query = query.with_cursor(c);
    }
    if let Some(l) = parsed.limit {
        query = query.with_limit(l);
    }
    query.validate().map_err(|err| err.to_string())?;
    Ok(query)
}
