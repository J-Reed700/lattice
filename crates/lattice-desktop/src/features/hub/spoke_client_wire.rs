//! Wire parsers and bounded HTTP body helpers for [`super::spoke_client`].

use super::spoke_client::{RemoteMemorySyncScopeSummary, SpokeError, SpokeRememberOutcome};
use crate::features::hub::repository::pull_sync_store::{
    RemoteManifestDoc, RemoteMemorySyncEntry, RemoteVaultSummary,
};
use lattice_hub::domain::{Sensitivity, Trust};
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

pub(super) fn parse_scope_summary(
    payload: &Value,
) -> Result<RemoteMemorySyncScopeSummary, SpokeError> {
    let summary = payload
        .get("scopeSummary")
        .ok_or_else(|| SpokeError::Protocol("memory sync missing scopeSummary".into()))?;
    let include_personal_memory = summary
        .get("includePersonalMemory")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            SpokeError::Protocol("memory sync scopeSummary missing includePersonalMemory".into())
        })?;
    let vaults_arr = summary
        .get("accessibleVaults")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            SpokeError::Protocol("memory sync scopeSummary missing accessibleVaults".into())
        })?;
    let mut accessible_vaults = Vec::with_capacity(vaults_arr.len());
    for entry in vaults_arr {
        let vault_id = entry.as_str().ok_or_else(|| {
            SpokeError::Protocol("memory sync accessibleVaults must contain strings".into())
        })?;
        accessible_vaults.push(vault_id.to_owned());
    }
    Ok(RemoteMemorySyncScopeSummary {
        include_personal_memory,
        accessible_vaults,
    })
}

pub(super) fn parse_remote_memory_sync_entry(
    entry: &Value,
) -> Result<RemoteMemorySyncEntry, SpokeError> {
    let required_str = |obj: &Value, field: &str| -> Result<String, SpokeError> {
        obj.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SpokeError::Protocol(format!("memory sync entry missing '{field}'")))
    };
    let id = required_str(entry, "id")?;
    let statement = required_str(entry, "statement")?;
    let kind = required_str(entry, "kind")?;
    let status = required_str(entry, "status")?;
    let created_at = required_str(entry, "createdAt")?;
    let updated_at = required_str(entry, "updatedAt")?;
    let origin_operation_id = entry
        .get("originOperationId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);

    let scope = entry
        .get("scope")
        .ok_or_else(|| SpokeError::Protocol("memory sync entry missing 'scope'".into()))?;
    let scope_kind = required_str(scope, "kind")?;
    let vault_id = match scope_kind.as_str() {
        "personal" => None,
        "space" => Some(required_str(scope, "vaultId")?),
        other => {
            return Err(SpokeError::Protocol(format!(
                "unsupported memory sync scope '{other}'"
            )));
        }
    };

    let validity = entry.get("validity");
    let valid_from = validity
        .and_then(|v| v.get("validFrom"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let valid_until = validity
        .and_then(|v| v.get("validUntil"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let verified_at = validity
        .and_then(|v| v.get("verifiedAt"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(RemoteMemorySyncEntry {
        id,
        statement,
        kind,
        scope_kind,
        vault_id,
        status,
        valid_from,
        valid_until,
        verified_at,
        origin_operation_id,
        created_at,
        updated_at,
    })
}

pub(super) fn parse_manifest_doc(
    entry: &Value,
    fallback_instance: &str,
) -> Result<RemoteManifestDoc, SpokeError> {
    let required_str = |obj: &Value, field: &str| -> Result<String, SpokeError> {
        obj.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SpokeError::Protocol(format!("manifest entry missing '{field}'")))
    };
    let document_id = required_str(entry, "documentId")?;
    let sha256 = required_str(entry, "sha256")?;
    let filename = required_str(entry, "filename")?;
    let title = entry
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&filename)
        .to_owned();
    let mime_type = entry
        .get("mimeType")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let source_url = entry
        .get("sourceUrl")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let size_bytes = entry.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
    let created_at = required_str(entry, "createdAt")?;
    let updated_at = required_str(entry, "updatedAt")?;

    let mut vaults = Vec::new();
    if let Some(arr) = entry.get("vaults").and_then(Value::as_array) {
        for v in arr {
            let id = required_str(v, "id")?;
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let sens_raw = required_str(v, "sensitivity")?;
            let sensitivity = Sensitivity::from_str(&sens_raw).map_err(|err| {
                SpokeError::Protocol(format!("invalid vault sensitivity '{sens_raw}': {err}"))
            })?;
            vaults.push(RemoteVaultSummary {
                id,
                name,
                sensitivity,
            });
        }
    }

    let prov = entry.get("provenance");
    let provenance_instance = prov
        .and_then(|p| p.get("instance"))
        .and_then(Value::as_str)
        .unwrap_or(fallback_instance)
        .to_owned();
    let provenance_client = prov
        .and_then(|p| p.get("client"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let provenance_trust = match prov.and_then(|p| p.get("trust")).and_then(Value::as_str) {
        Some("owner") => Trust::Owner,
        Some("client") => Trust::Client,
        _ => Trust::Untrusted,
    };
    let provenance_observed_at = prov
        .and_then(|p| p.get("observedAt"))
        .and_then(Value::as_str)
        .unwrap_or(&created_at)
        .to_owned();

    Ok(RemoteManifestDoc {
        document_id,
        sha256,
        filename,
        title,
        mime_type,
        source_url,
        size_bytes,
        vaults,
        provenance_instance,
        provenance_client,
        provenance_trust,
        provenance_observed_at,
        created_at,
        updated_at,
    })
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
