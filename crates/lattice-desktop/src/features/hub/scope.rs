//! Pure scope helpers, persistence codecs, and opaque cursor encoding.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, NaiveDateTime, Utc};
use lattice_hub::domain::{
    Capability, CapabilitySet, Cursor, HubError, HubResult, Sensitivity, Trust, VaultId,
    VaultSelector,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::str::FromStr;

/// Numeric rank matching the sensitivity ordering in SQL `CASE` expressions.
pub fn sensitivity_rank(sensitivity: Sensitivity) -> i64 {
    match sensitivity {
        Sensitivity::Public => 0,
        Sensitivity::Personal => 1,
        Sensitivity::Sensitive => 2,
        Sensitivity::Restricted => 3,
    }
}

/// Fixed-width UTC RFC 3339 timestamp with millisecond precision (`...Z`),
/// matching SQLite's `strftime('%Y-%m-%dT%H:%M:%fZ', 'now')` so TEXT cursor
/// comparisons stay strictly chronological across mixed writers.
pub fn now_utc_millis() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Parses a stored sensitivity label, failing closed with an internal error on
/// unexpected values.
pub fn parse_sensitivity(raw: &str) -> HubResult<Sensitivity> {
    Sensitivity::from_str(raw)
        .map_err(|err| HubError::Internal(format!("invalid sensitivity in database: {err}")))
}

/// Parses a stored document-provenance trust level.
pub fn parse_trust(raw: &str) -> HubResult<Trust> {
    match raw {
        "owner" => Ok(Trust::Owner),
        "client" => Ok(Trust::Client),
        "untrusted" => Ok(Trust::Untrusted),
        other => Err(HubError::Internal(format!(
            "invalid provenance trust in database: {other}"
        ))),
    }
}

/// Serializes a [`VaultSelector`] for storage in `hub_grants`.
pub fn encode_vault_selector(selector: &VaultSelector) -> HubResult<String> {
    serde_json::to_string(selector)
        .map_err(|err| HubError::Internal(format!("failed to serialize vault selector: {err}")))
}

/// Deserializes a [`VaultSelector`] from `hub_grants`.
pub fn decode_vault_selector(raw: &str) -> HubResult<VaultSelector> {
    serde_json::from_str(raw)
        .map_err(|err| HubError::Internal(format!("invalid vault selector in database: {err}")))
}

/// Serializes a [`CapabilitySet`] as a deterministic comma-separated list.
pub fn encode_capabilities(capabilities: CapabilitySet) -> String {
    capabilities
        .iter()
        .map(Capability::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// Parses a comma-separated list of capabilities from `hub_grants`.
pub fn decode_capabilities(raw: &str) -> HubResult<CapabilitySet> {
    let mut caps = CapabilitySet::empty();
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cap = Capability::from_str(trimmed)
            .map_err(|err| HubError::Internal(format!("invalid capability in database: {err}")))?;
        caps.insert(cap);
    }
    Ok(caps)
}

/// Formats a [`VaultSelector`] into a stable JSON array when it is `Only(...)`.
pub fn vault_ids_json(vaults: &BTreeSet<VaultId>) -> HubResult<String> {
    let ids: Vec<&str> = vaults.iter().map(VaultId::as_str).collect();
    serde_json::to_string(&ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize vault ids: {err}")))
}

/// Parses RFC3339 or SQLite `CURRENT_TIMESTAMP` (`YYYY-MM-DD HH:MM:SS`) strings.
pub fn parse_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f") {
        return Some(DateTime::from_naive_utc_and_offset(naive, Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return Some(DateTime::from_naive_utc_and_offset(naive, Utc));
    }
    None
}

/// [`parse_timestamp`] for a value the row cannot do without.
pub fn required_timestamp(column: &str, raw: &str) -> HubResult<DateTime<Utc>> {
    parse_timestamp(raw)
        .ok_or_else(|| HubError::Internal(format!("corrupt {column} timestamp: {raw}")))
}

/// What was read from one row of a page, or `None` for a damaged row, which is
/// logged and left out. Failing the page instead would hide every sound row
/// behind the damaged one, and a spoke would ask for that page again for good:
/// to it, an error inside the hub is an outage.
pub fn sound_row<T>(kind: &'static str, id: &str, read: HubResult<T>) -> Option<T> {
    read.inspect_err(|error| {
        tracing::error!(kind, id, %error, "Left a damaged row out of a hub page");
    })
    .ok()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReadCursorPayload {
    doc_id: String,
    after_chunk_index: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RecallCursorPayload {
    created_at: String,
    id: String,
}

/// Encodes a deterministic keyset cursor for `SourceReader::read`.
pub fn encode_read_cursor(doc_id: &str, after_chunk_index: i64) -> HubResult<Cursor> {
    let payload = ReadCursorPayload {
        doc_id: doc_id.to_owned(),
        after_chunk_index,
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| HubError::Internal(format!("failed to encode read cursor: {err}")))?;
    Cursor::new(URL_SAFE_NO_PAD.encode(bytes))
        .map_err(|err| HubError::Internal(format!("encoded read cursor is invalid: {err}")))
}

/// Decodes and validates a `SourceReader::read` cursor.
pub fn decode_read_cursor(cursor: &Cursor) -> HubResult<(String, i64)> {
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor.as_str())
        .map_err(|_| HubError::InvalidCursor)?;
    let payload: ReadCursorPayload =
        serde_json::from_slice(&bytes).map_err(|_| HubError::InvalidCursor)?;
    if payload.doc_id.trim().is_empty() || payload.after_chunk_index < 0 {
        return Err(HubError::InvalidCursor);
    }
    Ok((payload.doc_id, payload.after_chunk_index))
}

/// Encodes a deterministic `(created_at, id)` keyset cursor for `MemoryRecall`.
pub fn encode_recall_cursor(created_at: &str, id: &str) -> HubResult<Cursor> {
    let payload = RecallCursorPayload {
        created_at: created_at.to_owned(),
        id: id.to_owned(),
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| HubError::Internal(format!("failed to encode recall cursor: {err}")))?;
    Cursor::new(URL_SAFE_NO_PAD.encode(bytes))
        .map_err(|err| HubError::Internal(format!("encoded recall cursor is invalid: {err}")))
}

/// Decodes and validates a `MemoryRecall` cursor.
pub fn decode_recall_cursor(cursor: &Cursor) -> HubResult<(String, String)> {
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor.as_str())
        .map_err(|_| HubError::InvalidCursor)?;
    let payload: RecallCursorPayload =
        serde_json::from_slice(&bytes).map_err(|_| HubError::InvalidCursor)?;
    if payload.created_at.trim().is_empty() || payload.id.trim().is_empty() {
        return Err(HubError::InvalidCursor);
    }
    Ok((payload.created_at, payload.id))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SyncSeqCursorPayload {
    sync_seq: i64,
    id: String,
}

/// Encodes a deterministic `(sync_seq, id)` keyset cursor for pull-sync feeds
/// (`DocumentManifest` and `MemorySyncFeed`).
pub fn encode_sync_seq_cursor(sync_seq: i64, id: &str) -> HubResult<Cursor> {
    let payload = SyncSeqCursorPayload {
        sync_seq,
        id: id.to_owned(),
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| HubError::Internal(format!("failed to encode sync_seq cursor: {err}")))?;
    Cursor::new(URL_SAFE_NO_PAD.encode(bytes))
        .map_err(|err| HubError::Internal(format!("encoded sync_seq cursor is invalid: {err}")))
}

/// Decodes and validates a `(sync_seq, id)` pull-sync keyset cursor.
pub fn decode_sync_seq_cursor(cursor: &Cursor) -> HubResult<(i64, String)> {
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor.as_str())
        .map_err(|_| HubError::InvalidCursor)?;
    let payload: SyncSeqCursorPayload =
        serde_json::from_slice(&bytes).map_err(|_| HubError::InvalidCursor)?;
    if payload.sync_seq < 0 || payload.id.trim().is_empty() {
        return Err(HubError::InvalidCursor);
    }
    Ok((payload.sync_seq, payload.id))
}
