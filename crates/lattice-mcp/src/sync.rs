//! Authenticated pull-sync document manifest endpoint (`GET /v1/sync/documents`).
//!
//! Exposed over HTTP rather than MCP `tools/list` so bulk sync metadata does not
//! consume LLM tool-definition context.

use std::collections::BTreeSet;

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_hub::domain::{
    Cursor, ManifestEntry, ManifestQuery, Provenance, VaultId, VaultSelector, VaultSummary,
    MAX_MANIFEST_LIMIT,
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

/// Handles `GET /v1/sync/documents` with deterministic keyset pagination.
///
/// Query parameters:
/// - `cursor`: optional opaque cursor from a previous response
/// - `limit`: optional page size (`1..=MAX_MANIFEST_LIMIT`)
/// - `vault`: repeatable optional vault ID filter (omit for all granted vaults)
pub(crate) async fn handle_sync_documents(
    State(state): State<AppState>,
    headers: HeaderMap,
    RawQuery(raw_query): RawQuery,
) -> Response {
    let principal = match state.auth.principal(&headers).await {
        Ok(principal) => principal,
        Err(err) => return err.into_response(),
    };

    let query = match parse_manifest_query(raw_query.as_deref()) {
        Ok(query) => query,
        Err(message) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "code": "invalid_query",
                    "message": message,
                })),
            )
                .into_response();
        }
    };

    match state.hub.list_documents(&principal, query).await {
        Ok(page) => {
            let wire = WireManifestPage {
                hub_instance_id: state.hub.instance_id().as_str().to_owned(),
                items: page.items.iter().map(WireManifestEntry::from).collect(),
                next_cursor: page.next.map(|c| c.into_inner()),
            };
            (StatusCode::OK, Json(wire)).into_response()
        }
        Err(err) => hub_error_response(&err, false),
    }
}

fn parse_manifest_query(raw_query: Option<&str>) -> Result<ManifestQuery, String> {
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
                        if parsed == 0 || parsed > MAX_MANIFEST_LIMIT {
                            return Err(format!(
                                "invalid limit: must be between 1 and {MAX_MANIFEST_LIMIT}"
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

    let mut query = ManifestQuery::new(selector);
    if let Some(c) = cursor {
        query = query.with_cursor(c);
    }
    if let Some(l) = limit {
        query = query.with_limit(l);
    }
    query.validate().map_err(|err| err.to_string())?;
    Ok(query)
}
