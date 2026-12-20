//! Read-only pull-sync contracts (hub → local full document & blob sync).

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::access::{GrantableSensitivity, Provenance, VaultSelector};
use super::ids::{ContentDigest, VaultId};
use super::ingest::ImportFilename;
use super::records::{Cursor, QueryValidationError};

/// Default number of document manifest entries returned per page.
pub const DEFAULT_MANIFEST_LIMIT: usize = 50;

/// Maximum document manifest entries per page.
///
/// Bound dictated by HTTP JSON response size and per-request memory budgets;
/// callers paginate deterministically using [`Cursor`].
pub const MAX_MANIFEST_LIMIT: usize = 200;

/// Incrementally readable, `Send` byte stream for staged blob uploads and
/// hub → local blob downloads.
pub type BlobStream = Box<dyn tokio::io::AsyncRead + Unpin + Send>;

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

/// Streaming read handle returned by [`crate::ports::BlobReader::open_blob`].
pub struct BlobDownload {
    /// Verified SHA-256 content digest.
    pub sha256: ContentDigest,
    /// Total byte length of the blob.
    pub size_bytes: u64,
    /// Optional MIME type from the referencing library document.
    pub mime_type: Option<String>,
    /// Incremental byte stream (omitted from `Debug`).
    pub stream: BlobStream,
}

impl fmt::Debug for BlobDownload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlobDownload")
            .field("sha256", &self.sha256)
            .field("size_bytes", &self.size_bytes)
            .field("mime_type", &self.mime_type)
            .field("stream", &"<stream>")
            .finish()
    }
}
