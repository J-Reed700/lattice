//! Read-only pull-sync contracts (hub → local full document & blob sync).

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::access::{GrantableSensitivity, Provenance, VaultSelector};
use super::ids::{ContentDigest, MemoryId, OperationId, VaultId};
use super::ingest::ImportFilename;
use super::records::{Cursor, FactKind, FactScope, QueryValidationError, Validity};

/// Default number of document manifest entries returned per page.
pub const DEFAULT_MANIFEST_LIMIT: usize = 50;

/// Maximum document manifest entries per page.
///
/// Bound dictated by HTTP JSON response size and per-request memory budgets;
/// callers paginate deterministically using [`Cursor`].
pub const MAX_MANIFEST_LIMIT: usize = 200;

/// Default number of memory sync entries returned per page.
pub const DEFAULT_MEMORY_SYNC_LIMIT: usize = 50;

/// Maximum memory sync entries per page.
///
/// Bound dictated by a 4 MiB HTTP response payload budget (200 entries × up to
/// 8 KiB statement + JSON metadata stays safely under 4 MiB); callers paginate
/// deterministically using [`Cursor`].
pub const MAX_MEMORY_SYNC_LIMIT: usize = 200;

/// Vault metadata attached to a [`ManifestEntry`].
///
/// Using [`GrantableSensitivity`] makes it unrepresentable for a `Restricted`
/// vault to ever appear in a manifest response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSummary {
    /// Stable vault (Lattice space) identifier.
    pub id: VaultId,
    /// Human-readable vault name.
    pub name: String,
    /// Classification ceiling guaranteed not to be `Restricted`.
    pub sensitivity: GrantableSensitivity,
}

/// One readable non-chat library document entry in the pull-sync manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// Stable Lattice document identifier on the hub.
    pub document_id: String,
    /// Content digest identifying the document's binary blob.
    pub sha256: ContentDigest,
    /// Validated single-segment filename safe for CAS adoption.
    pub filename: ImportFilename,
    /// Human-readable document title.
    pub title: String,
    /// Optional MIME media type.
    pub mime_type: Option<String>,
    /// Optional original source URL.
    pub source_url: Option<String>,
    /// Byte length of the underlying blob.
    pub size_bytes: u64,
    /// Granted vaults containing this document (never includes ungranted or `Restricted` vaults).
    pub vaults: Vec<VaultSummary>,
    /// Origin provenance metadata stamped on the hub.
    pub provenance: Provenance,
    /// Document creation timestamp on the hub.
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp on the hub.
    pub updated_at: DateTime<Utc>,
}

/// Parameters for deterministic `(created_at, id)` document manifest pagination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestQuery {
    /// Vaults requested by the caller (checked strictly against the grant).
    pub vaults: VaultSelector,
    /// Deterministic keyset cursor from a previous [`super::ListPage`].
    pub cursor: Option<Cursor>,
    /// Maximum entries to return (`1..=MAX_MANIFEST_LIMIT`).
    pub limit: usize,
}

impl ManifestQuery {
    /// Constructs a manifest query targeting `vaults` with [`DEFAULT_MANIFEST_LIMIT`].
    pub fn new(vaults: VaultSelector) -> Self {
        Self {
            vaults,
            cursor: None,
            limit: DEFAULT_MANIFEST_LIMIT,
        }
    }

    /// Sets the continuation cursor.
    pub fn with_cursor(mut self, cursor: Cursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Sets the requested page size.
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Validates pagination bounds before invoking the manifest port.
    pub fn validate(&self) -> Result<(), QueryValidationError> {
        if self.limit == 0 {
            return Err(QueryValidationError::ZeroLimit);
        }
        if self.limit > MAX_MANIFEST_LIMIT {
            return Err(QueryValidationError::LimitTooLarge {
                requested: self.limit,
                max: MAX_MANIFEST_LIMIT,
            });
        }
        Ok(())
    }
}

/// Metadata-only streaming read handle returned by [`crate::ports::BlobReader::open_blob`].
///
/// The transport byte stream lives in [`crate::ports::BlobDownload`] so
/// `domain/` stays free of `tokio::io::AsyncRead`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobDescriptor {
    /// Verified SHA-256 content digest.
    pub sha256: ContentDigest,
    /// Total byte length of the blob.
    pub size_bytes: u64,
    /// Optional MIME type from the referencing library document.
    pub mime_type: Option<String>,
}

/// Lifecycle status emitted in the explicit memory sync feed so spokes apply
/// tombstones instead of inferring deletions from absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySyncStatus {
    /// Active fact currently in force on the hub (may have future/past validity dates).
    Active,
    /// Explicitly forgotten/retracted on the hub.
    Forgotten,
    /// Completed/resolved without being retracted (distinct from `Forgotten`).
    Resolved,
    /// Replaced by a newer fact on the hub.
    Superseded,
}

impl MemorySyncStatus {
    /// Canonical lowercase representation used on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Forgotten => "forgotten",
            Self::Resolved => "resolved",
            Self::Superseded => "superseded",
        }
    }
}

impl fmt::Display for MemorySyncStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`MemorySyncStatus`] label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown memory sync status: {0}")]
pub struct ParseMemorySyncStatusError(pub String);

impl FromStr for MemorySyncStatus {
    type Err = ParseMemorySyncStatusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(Self::Active),
            "forgotten" => Ok(Self::Forgotten),
            "resolved" => Ok(Self::Resolved),
            "superseded" => Ok(Self::Superseded),
            other => Err(ParseMemorySyncStatusError(other.to_owned())),
        }
    }
}

/// One memory fact entry (including explicit `forgotten`/`resolved`/`superseded`
/// status) emitted by [`crate::ports::MemorySyncFeed`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncEntry {
    /// Stable hub ledger identifier.
    pub id: MemoryId,
    /// Natural-language statement of the fact.
    pub statement: String,
    /// Typed ledger category.
    pub kind: FactKind,
    /// Exposure scope on the hub.
    pub scope: FactScope,
    /// Explicit lifecycle status (never inferred by absence).
    pub status: MemorySyncStatus,
    /// Temporal validity timestamps (preserved verbatim during sync).
    pub validity: Validity,
    /// Client operation ID recorded when a spoke forwarded this memory, used
    /// to correlate round-tripped facts without fuzzy text matching.
    pub origin_operation_id: Option<OperationId>,
    /// Creation timestamp on the hub.
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp on the hub.
    pub updated_at: DateTime<Utc>,
}

/// Summary of the caller's effective memory-sync scope returned alongside each
/// [`MemorySyncPage`] so spokes can prune revoked local mirrors explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncScopeSummary {
    /// Whether global `personal`-scoped memories are currently permitted.
    pub include_personal_memory: bool,
    /// Currently accessible vault identifiers permitted by the caller's grant.
    pub accessible_vaults: Vec<VaultId>,
}

/// Page returned by [`crate::ports::MemorySyncFeed::list_memory_sync`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncPage {
    /// Memory entries in this deterministic `(updated_at, id)` page.
    pub items: Vec<MemorySyncEntry>,
    /// Continuation cursor when more entries remain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<Cursor>,
    /// High-water cursor for incremental follow-up syncs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<Cursor>,
    /// Effective scope snapshot for scope-revocation pruning on the spoke.
    pub scope_summary: MemorySyncScopeSummary,
}

/// Parameters for deterministic `(updated_at, id)` memory sync pagination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncQuery {
    /// Vaults requested by the caller (checked strictly against the grant).
    pub vaults: VaultSelector,
    /// Maximum entries to return (`1..=MAX_MEMORY_SYNC_LIMIT`).
    pub limit: usize,
    /// Deterministic keyset cursor from a previous [`super::ListPage`].
    pub cursor: Option<Cursor>,
}

impl MemorySyncQuery {
    /// Constructs a memory sync query targeting `vaults` with [`DEFAULT_MEMORY_SYNC_LIMIT`].
    pub fn new(vaults: VaultSelector) -> Self {
        Self {
            vaults,
            limit: DEFAULT_MEMORY_SYNC_LIMIT,
            cursor: None,
        }
    }

    /// Sets the requested page size.
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Sets the continuation cursor.
    pub fn with_cursor(mut self, cursor: Cursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Validates pagination bounds before invoking the memory sync feed port.
    pub fn validate(&self) -> Result<(), QueryValidationError> {
        if self.limit == 0 {
            return Err(QueryValidationError::ZeroLimit);
        }
        if self.limit > MAX_MEMORY_SYNC_LIMIT {
            return Err(QueryValidationError::LimitTooLarge {
                requested: self.limit,
                max: MAX_MEMORY_SYNC_LIMIT,
            });
        }
        Ok(())
    }
}
