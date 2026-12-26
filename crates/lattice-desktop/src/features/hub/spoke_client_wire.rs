//! Wire parsers and bounded HTTP body helpers for [`super::spoke_client`].

use super::spoke_client::{
    RemoteManifestPage, RemoteMemorySyncPage, RemoteMemorySyncScopeSummary, SpokeError,
    SpokeRememberOutcome, SpokeWithdrawOutcome,
};
use crate::features::hub::repository::pull_sync_store::{
    RemoteManifestDoc, RemoteMemorySyncEntry, RemoteVaultSummary,
};
use lattice_hub::domain::{GrantableSensitivity, ImportFilename, Trust};
use lattice_mcp::{
    WireFactScope, WireManifestEntry, WireManifestPage, WireMemorySyncEntry, WireMemorySyncPage,
    WireWithdrawReceipt,
};
use reqwest::header::{HeaderValue, AUTHORIZATION};
use reqwest::Response;
use serde_json::Value;
use std::str::FromStr;
use zeroize::Zeroizing;

pub(super) async fn read_bounded_bytes(
    mut resp: Response,
    max_bytes: usize,
) -> Result<Vec<u8>, SpokeError> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(SpokeError::Protocol(format!(
                "hub response exceeded {max_bytes} byte limit"
            )));
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(SpokeError::Protocol(format!(
                "hub response exceeded {max_bytes} byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub(super) async fn read_bounded_text(mut resp: Response, max_bytes: usize) -> String {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = max_bytes.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        if let Some(slice) = chunk.get(..take) {
            out.extend_from_slice(slice);
        }
        if take < chunk.len() {
            break;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn parse_proposal_outcome(
    tool: &str,
    structured: &Value,
) -> Result<SpokeRememberOutcome, SpokeError> {
    let disposition = structured
        .get("disposition")
        .and_then(Value::as_str)
        .ok_or_else(|| SpokeError::Protocol(format!("{tool} response missing disposition")))?
        .to_owned();
    let proposal_id = structured
        .get("proposalId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let memory_id = structured
        .get("fact")
        .and_then(|fact| fact.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let already_existed = structured
        .get("alreadyExisted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let queue_reason = structured
        .get("queueReason")
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(SpokeRememberOutcome {
        disposition,
        proposal_id,
        memory_id,
        already_existed,
        queue_reason,
    })
}

pub(super) fn parse_withdraw_receipt(
    wire: WireWithdrawReceipt,
) -> Result<SpokeWithdrawOutcome, SpokeError> {
    if wire.state.trim().is_empty() {
        return Err(SpokeError::Protocol(
            "withdraw response missing state".into(),
        ));
    }
    Ok(SpokeWithdrawOutcome {
        state: wire.state,
        withdrawn: wire.withdrawn,
        memory_id: wire.memory_id.filter(|s| !s.trim().is_empty()),
    })
}

pub(super) fn parse_manifest_page(
    wire: WireManifestPage,
) -> Result<RemoteManifestPage, SpokeError> {
    if wire.hub_instance_id.trim().is_empty() {
        return Err(SpokeError::Protocol(
            "manifest missing hubInstanceId".into(),
        ));
    }
    let mut items = Vec::with_capacity(wire.items.len());
    for entry in wire.items {
        items.push(convert_manifest_doc(entry, &wire.hub_instance_id)?);
    }
    Ok(RemoteManifestPage {
        hub_instance_id: wire.hub_instance_id,
        items,
        next_cursor: wire.next_cursor.filter(|s| !s.trim().is_empty()),
        watermark: wire.watermark.filter(|s| !s.trim().is_empty()),
        omitted: wire.omitted,
    })
}

fn convert_manifest_doc(
    entry: WireManifestEntry,
    fallback_instance: &str,
) -> Result<RemoteManifestDoc, SpokeError> {
    let mut vaults = Vec::with_capacity(entry.vaults.len());
    for v in entry.vaults {
        // Reject `Sensitivity::Restricted` and unknown sensitivity labels on the wire.
        let grantable = GrantableSensitivity::from_str(&v.sensitivity).map_err(|err| {
            SpokeError::Protocol(format!(
                "invalid vault sensitivity '{}': {err}",
                v.sensitivity
            ))
        })?;
        let name = if v.name.is_empty() {
            v.id.clone()
        } else {
            v.name
        };
        vaults.push(RemoteVaultSummary {
            id: v.id,
            name,
            sensitivity: grantable.as_sensitivity(),
        });
    }

    let filename = ImportFilename::new(entry.filename)
        .map_err(|err| SpokeError::Protocol(format!("invalid manifest filename: {err}")))?
        .into_inner();
    let title = if entry.title.is_empty() {
        filename.clone()
    } else {
        entry.title
    };
    let provenance_instance = if entry.provenance.instance.is_empty() {
        fallback_instance.to_owned()
    } else {
        entry.provenance.instance
    };
    let provenance_trust = match entry.provenance.trust.as_str() {
        "owner" => Trust::Owner,
        "client" => Trust::Client,
        _ => Trust::Untrusted,
    };
    let provenance_observed_at = if entry.provenance.observed_at.is_empty() {
        entry.created_at.clone()
    } else {
        entry.provenance.observed_at
    };

    Ok(RemoteManifestDoc {
        document_id: entry.document_id,
        sha256: entry.sha256,
        filename,
        title,
        mime_type: entry.mime_type,
        source_url: entry.source_url,
        size_bytes: entry.size_bytes,
        vaults,
        provenance_instance,
        provenance_client: entry.provenance.client,
        provenance_trust,
        provenance_observed_at,
        created_at: entry.created_at,
        updated_at: entry.updated_at,
    })
}

pub(super) fn parse_memory_sync_page(
    wire: WireMemorySyncPage,
) -> Result<RemoteMemorySyncPage, SpokeError> {
    if wire.hub_instance_id.trim().is_empty() {
        return Err(SpokeError::Protocol(
            "memory sync missing hubInstanceId".into(),
        ));
    }
    let items = wire
        .items
        .into_iter()
        .map(convert_memory_sync_entry)
        .collect();
    Ok(RemoteMemorySyncPage {
        hub_instance_id: wire.hub_instance_id,
        items,
        next_cursor: wire.next_cursor.filter(|s| !s.trim().is_empty()),
        watermark: wire.watermark.filter(|s| !s.trim().is_empty()),
        omitted: wire.omitted,
        scope_summary: RemoteMemorySyncScopeSummary {
            include_personal_memory: wire.scope_summary.include_personal_memory,
            accessible_vaults: wire.scope_summary.accessible_vaults,
        },
    })
}

fn convert_memory_sync_entry(entry: WireMemorySyncEntry) -> RemoteMemorySyncEntry {
    let (scope_kind, vault_id) = match entry.scope {
        WireFactScope::Personal => ("personal".to_owned(), None),
        WireFactScope::Space { vault_id } => ("space".to_owned(), Some(vault_id)),
    };
    RemoteMemorySyncEntry {
        id: entry.id,
        statement: entry.statement,
        kind: entry.kind,
        scope_kind,
        vault_id,
        status: entry.status,
        valid_from: entry.validity.valid_from,
        valid_until: entry.validity.valid_until,
        verified_at: entry.validity.verified_at,
        origin_operation_id: entry.origin_operation_id.filter(|s| !s.trim().is_empty()),
        created_at: entry.created_at,
        updated_at: entry.updated_at,
    }
}

pub(super) fn build_auth_header(token: &Zeroizing<String>) -> Result<HeaderValue, SpokeError> {
    let raw = Zeroizing::new(format!("Bearer {}", token.as_str()));
    let mut header = HeaderValue::from_str(raw.as_str()).map_err(|_| SpokeError::InvalidToken)?;
    header.set_sensitive(true);
    Ok(header)
}

pub(super) fn auth_header_name() -> reqwest::header::HeaderName {
    AUTHORIZATION
}
