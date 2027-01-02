use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::sync::crypto::{base64_bytes, is_valid_sha256_hex};

/// Minimum AEAD nonce length in bytes (96-bit AES-GCM / ChaCha20-Poly1305).
const MIN_E2EE_NONCE_BYTES: usize = 12;
/// Maximum AEAD nonce length in bytes (covers 192-bit XChaCha20-Poly1305 and 256-bit schemes).
const MAX_E2EE_NONCE_BYTES: usize = 32;

/// Opaque zero-knowledge E2EE envelope stored alongside a synced document head,
/// operation, or conflict record.
///
/// The sync server never inspects or decrypts `ciphertext`. `ciphertext` and
/// `nonce` serialize as standard base64 strings on the JSON wire and map to
/// PostgreSQL `BYTEA`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeEnvelope {
    #[serde(with = "base64_bytes")]
    pub ciphertext: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub nonce: Vec<u8>,
    pub key_epoch: i32,
    pub aad_version: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_refs: Option<Vec<String>>,
}

impl E2eeEnvelope {
    pub fn validate(&self) -> AppResult<()> {
        if self.ciphertext.is_empty() {
            return Err(AppError::Validation(
                "encrypted envelope ciphertext must not be empty".to_string(),
            ));
        }
        if !(MIN_E2EE_NONCE_BYTES..=MAX_E2EE_NONCE_BYTES).contains(&self.nonce.len()) {
            return Err(AppError::Validation(format!(
                "encrypted envelope nonce must be between {MIN_E2EE_NONCE_BYTES} and {MAX_E2EE_NONCE_BYTES} bytes",
            )));
        }
        if self.key_epoch < 0 {
            return Err(AppError::Validation(
                "encrypted envelope key_epoch must be non-negative".to_string(),
            ));
        }
        if self.aad_version < 1 {
            return Err(AppError::Validation(
                "encrypted envelope aad_version must be positive".to_string(),
            ));
        }
        if let Some(refs) = &self.chunk_refs {
            for chunk_ref in refs {
                if !is_valid_sha256_hex(chunk_ref) {
                    return Err(AppError::Validation(format!(
                        "invalid SHA-256 hex chunk reference: {chunk_ref}",
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Keyset pagination cursor for pending conflicts ordered by `(created_at ASC, id ASC)`.
///
/// Encoded as URL-safe base64 without padding over `<timestamp_micros>:<id>`,
/// preserving PostgreSQL `TIMESTAMPTZ` microsecond precision exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictCursor {
    pub created_at: DateTime<Utc>,
    pub id: i64,
}

impl ConflictCursor {
    pub fn new(created_at: DateTime<Utc>, id: i64) -> Self {
        Self { created_at, id }
    }

    pub fn encode(&self) -> String {
        let raw = format!("{}:{}", self.created_at.timestamp_micros(), self.id);
        URL_SAFE_NO_PAD.encode(raw.as_bytes())
    }

    pub fn decode(encoded: &str) -> AppResult<Self> {
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded.as_bytes())
            .map_err(|_| AppError::Validation("invalid conflict cursor".to_string()))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| AppError::Validation("invalid conflict cursor".to_string()))?;
        let (micros_str, id_str) = text
            .split_once(':')
            .ok_or_else(|| AppError::Validation("invalid conflict cursor".to_string()))?;
        let micros = micros_str
            .parse::<i64>()
            .map_err(|_| AppError::Validation("invalid conflict cursor".to_string()))?;
        let id = id_str
            .parse::<i64>()
            .map_err(|_| AppError::Validation("invalid conflict cursor".to_string()))?;
        if id <= 0 {
            return Err(AppError::Validation("invalid conflict cursor".to_string()));
        }
        let created_at = DateTime::<Utc>::from_timestamp_micros(micros)
            .ok_or_else(|| AppError::Validation("invalid conflict cursor".to_string()))?;
        Ok(Self { created_at, id })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterDeviceRequest {
    pub device_id: Uuid,
    pub device_name: String,
    /// Optional per-device bearer token to register in `sync_devices`.
    /// Stored strictly as its SHA-256 digest; never stored in plaintext.
    #[serde(default)]
    pub device_token: Option<String>,
    /// Optional per-device public key (e.g. Ed25519 / X25519 identity key).
    #[serde(default)]
    pub public_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceResponse {
    pub device_id: Uuid,
    pub device_name: String,
    pub last_seen_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeDeviceResponse {
    pub device_id: Uuid,
    pub revoked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkUploadResponse {
    pub chunk_hash: String,
    pub byte_len: usize,
    pub created: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncAction {
    Create,
    Update,
    Delete,
}

impl SyncAction {
    pub fn as_db_str(&self) -> &'static str {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushChange {
    pub client_op_id: Uuid,
    pub action: SyncAction,
    pub path: String,
    pub title: Option<String>,
    pub content: Option<String>,
    pub content_hash: Option<String>,
    pub base_version: Option<i64>,
    /// Optional zero-knowledge E2EE payload. When supplied, `title` and
    /// `content` must be omitted so plaintext never reaches the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<E2eeEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushChangesRequest {
    pub device_id: Uuid,
    pub changes: Vec<PushChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullChangesRequest {
    pub device_id: Uuid,
    pub since_seq: Option<i64>,
    pub limit: Option<i64>,
    /// Optional opaque keyset cursor for continuing pending conflict pagination.
    #[serde(default)]
    pub conflict_cursor: Option<String>,
    /// Optional page size for pending conflicts (clamped to HTTP payload guard).
    #[serde(default)]
    pub conflict_limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<E2eeEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStatus {
    Pending,
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl ConflictStatus {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictInfo {
    pub id: i64,
    pub path: String,
    pub server_version: Option<i64>,
    pub incoming_base_version: Option<i64>,
    pub status: ConflictStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<E2eeEnvelope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListConflictsResponse {
    pub conflicts: Vec<ConflictInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushChangesResponse {
    pub accepted_paths: Vec<String>,
    pub conflicts: Vec<ConflictInfo>,
    pub high_watermark_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullChangesResponse {
    pub changes: Vec<ChangeSummary>,
    pub conflicts: Vec<ConflictInfo>,
    pub next_seq: i64,
    /// Opaque keyset pagination cursor for fetching subsequent pages of
    /// pending conflicts when more remain beyond this page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AckRequest {
    pub device_id: Uuid,
    pub ack_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AckResponse {
    pub device_id: Uuid,
    pub last_acked_seq: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    ResolvedLocal,
    ResolvedRemote,
    ResolvedMerge,
}

impl ConflictResolution {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            Self::ResolvedLocal => "resolved_local",
            Self::ResolvedRemote => "resolved_remote",
            Self::ResolvedMerge => "resolved_merge",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveConflictRequest {
    pub device_id: Uuid,
    pub conflict_id: i64,
    pub resolution: ConflictResolution,
    pub merged_content: Option<String>,
    /// Optional E2EE envelope for zero-knowledge `resolved_merge` resolutions
    /// (mutually exclusive with plaintext `merged_content`).
    #[serde(default)]
    pub merged_envelope: Option<E2eeEnvelope>,
    /// The document version the user was looking at when they resolved this.
    /// Left out, it is the version the conflict was recorded against.
    #[serde(default)]
    pub head_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncStatusResponse {
    pub device_id: Uuid,
    pub last_acked_seq: i64,
    pub pending_conflicts: i64,
    pub synced_documents: i64,
    pub server_high_watermark_seq: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::crypto::sha256_hex;

    #[test]
    fn conflict_cursor_round_trips_microsecond_precision_and_rejects_garbage() {
        let ts = DateTime::<Utc>::from_timestamp_micros(1_735_689_600_123_456).unwrap();
        let cursor = ConflictCursor::new(ts, 42);
        let encoded = cursor.encode();
        let decoded = ConflictCursor::decode(&encoded).unwrap();
        assert_eq!(decoded, cursor);

        for bad in [
            "",
            "not-base64!!!",
            &URL_SAFE_NO_PAD.encode(b"missing-colon"),
            &URL_SAFE_NO_PAD.encode(b"abc:12"),
            &URL_SAFE_NO_PAD.encode(b"1000:0"),
            &URL_SAFE_NO_PAD.encode(b"1000:-5"),
        ] {
            assert!(matches!(
                ConflictCursor::decode(bad),
                Err(AppError::Validation(_))
            ));
        }
    }

    #[test]
    fn e2ee_envelope_validates_and_serializes_as_base64() {
        let chunk_hash = sha256_hex(b"encrypted-chunk-0");
        let envelope = E2eeEnvelope {
            ciphertext: vec![1, 2, 3, 4, 5],
            nonce: vec![9; 24],
            key_epoch: 1,
            aad_version: 1,
            chunk_refs: Some(vec![chunk_hash.clone()]),
        };
        envelope.validate().unwrap();
        let json = serde_json::to_value(&envelope).unwrap();
        assert!(json["ciphertext"].is_string());
        assert!(json["nonce"].is_string());
        let roundtrip: E2eeEnvelope = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, envelope);

        let mut bad_nonce = envelope.clone();
        bad_nonce.nonce = vec![0; 8];
        assert!(bad_nonce.validate().is_err());

        let mut bad_ref = envelope.clone();
        bad_ref.chunk_refs = Some(vec!["not-a-sha256".into()]);
        assert!(bad_ref.validate().is_err());

        let mut empty_ct = envelope;
        empty_ct.ciphertext.clear();
        assert!(empty_ct.validate().is_err());
    }

    #[test]
    fn legacy_wire_payloads_deserialize_without_v2_fields() {
        let legacy_pull: PullChangesRequest = serde_json::from_value(serde_json::json!({
            "device_id": Uuid::now_v7(),
            "since_seq": 5,
            "limit": 100
        }))
        .unwrap();
        assert!(legacy_pull.conflict_cursor.is_none());
        assert!(legacy_pull.conflict_limit.is_none());

        let legacy_push: PushChange = serde_json::from_value(serde_json::json!({
            "client_op_id": Uuid::now_v7(),
            "action": "create",
            "path": "note.md",
            "title": "Hi",
            "content": "Body",
            "content_hash": null,
            "base_version": 0
        }))
        .unwrap();
        assert!(legacy_push.envelope.is_none());
    }
}
