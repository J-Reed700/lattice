//! Staged blob upload and document import contracts (spoke → hub uplink).

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::ids::{ContentDigest, InstanceId, VaultId};
use super::records::DocumentRef;

/// Streaming chunk buffer size used when hashing and writing uploaded blobs.
///
/// Bound dictated by memory safety so large uploads stream incrementally with
/// fixed heap overhead rather than loading the entire payload into RAM (§10).
pub const BLOB_STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// Default maximum size of a single staged blob upload (256 MiB).
///
/// Bound dictated by disk-exhaustion DoS protection on the hub server (§10).
pub const DEFAULT_MAX_BLOB_BYTES: u64 = 256 * 1024 * 1024;

/// Default total staging directory quota (2 GiB).
///
/// Bound dictated by disk-exhaustion DoS protection against unconsumed staged
/// uploads accumulating on the hub server (§10).
pub const DEFAULT_STAGING_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Default retention window before unclaimed staged blobs and crashed `.part`
/// files are swept (24 hours).
///
/// Bound dictated by staging disk reclamation (§8, §10).
pub const DEFAULT_STAGING_TTL_SECS: u64 = 24 * 60 * 60;

/// Default deadline for streaming blob uploads (10 minutes).
///
/// Separate from [`super::DEFAULT_REQUEST_TIMEOUT`] so legitimate large files
/// up to [`DEFAULT_MAX_BLOB_BYTES`] can finish over typical uplinks without
/// tripping the interactive query deadline.
pub const DEFAULT_UPLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Maximum UTF-8 byte length of a single-segment [`ImportFilename`].
///
/// Bound dictated by POSIX/APFS/ext4 directory entry filename limits.
pub const MAX_FILENAME_BYTES: usize = 255;

/// Error returned when validating an [`ImportFilename`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidFilenameError {
    /// Filename was empty, blank, or had leading/trailing whitespace.
    #[error("filename cannot be empty or have leading/trailing whitespace")]
    EmptyOrWhitespace,
    /// Filename exceeded [`MAX_FILENAME_BYTES`].
    #[error("filename exceeds maximum length of {MAX_FILENAME_BYTES} bytes")]
    TooLong,
    /// Filename contained NUL or another control character.
    #[error("filename cannot contain control characters")]
    ControlChar,
    /// Filename contained `/` or `\`.
    #[error("filename cannot contain path separators")]
    PathSeparator,
    /// Filename was `.` or `..`.
    #[error("filename cannot be '.' or '..'")]
    ReservedSegment,
}

/// Validated single-segment filename safe for Content-Addressed Storage paths.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ImportFilename(String);

impl ImportFilename {
    /// Validates a single-segment filename with no traversal or control bytes.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidFilenameError> {
        let value = value.into();
        if value.trim().is_empty() || value.trim() != value {
            return Err(InvalidFilenameError::EmptyOrWhitespace);
        }
        if value.len() > MAX_FILENAME_BYTES {
            return Err(InvalidFilenameError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(InvalidFilenameError::ControlChar);
        }
        if value.contains('/') || value.contains('\\') {
            return Err(InvalidFilenameError::PathSeparator);
        }
        if value == "." || value == ".." {
            return Err(InvalidFilenameError::ReservedSegment);
        }
        Ok(Self(value))
    }

    /// Borrows the validated filename string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner string.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Debug for ImportFilename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ImportFilename").field(&self.0).finish()
    }
}

impl fmt::Display for ImportFilename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ImportFilename {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for ImportFilename {
    type Err = InvalidFilenameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for ImportFilename {
    type Error = InvalidFilenameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ImportFilename> for String {
    fn from(value: ImportFilename) -> Self {
        value.0
    }
}

/// Metadata supplied when adopting a staged blob into the hub library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportMeta {
    /// Original safe single-segment filename for CAS storage.
    pub filename: ImportFilename,
    /// Optional MIME media type (e.g. `application/pdf`).
    pub mime_type: Option<String>,
    /// Optional destination vault (Lattice space) to file the document into.
    pub target_vault: Option<VaultId>,
    /// Optional display title; defaults to `filename` when omitted.
    pub title: Option<String>,
    /// Optional original source URL recorded on the document.
    pub source_url: Option<String>,
    /// Optional originating spoke [`InstanceId`] recorded in provenance.
    pub origin_instance: Option<InstanceId>,
}

impl ImportMeta {
    /// Creates metadata with required safe `filename` and all optional fields unset.
    pub fn new(filename: ImportFilename) -> Self {
        Self {
            filename,
            mime_type: None,
            target_vault: None,
            title: None,
            source_url: None,
            origin_instance: None,
        }
    }

    /// Sets the optional MIME type.
    pub fn with_mime_type(mut self, mime_type: impl Into<String>) -> Self {
        self.mime_type = Some(mime_type.into());
        self
    }

    /// Sets the destination vault.
    pub fn with_target_vault(mut self, vault: VaultId) -> Self {
        self.target_vault = Some(vault);
        self
    }

    /// Sets the display title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Sets the original source URL.
    pub fn with_source_url(mut self, url: impl Into<String>) -> Self {
        self.source_url = Some(url.into());
        self
    }

    /// Sets the originating spoke instance ID.
    pub fn with_origin_instance(mut self, instance: InstanceId) -> Self {
        self.origin_instance = Some(instance);
        self
    }
}

/// Request to adopt a previously staged blob into the hub's library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRequest {
    /// Content digest identifying the staged blob.
    pub blob: ContentDigest,
    /// Document metadata and optional destination vault.
    pub meta: ImportMeta,
}

/// Outcome returned after adopting (or deduplicating) an imported document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReceipt {
    /// Imported (or pre-existing) document reference.
    pub document: DocumentRef,
    /// Destination vault the document was filed into, if any.
    pub vault: Option<VaultId>,
    /// `true` when the document already existed in the requested scope.
    pub already_existed: bool,
    /// `true` when extraction/chunking/embedding indexing was queued on the hub.
    pub indexing_queued: bool,
}

/// Visibility-scoped presence check result for `HEAD /v1/blobs/{sha256}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BlobPresence {
    /// Blob is staged by this client or already imported within `write_vaults`.
    Present { size_bytes: u64 },
    /// Blob is absent (or exists only outside the caller's `write_vaults`).
    Missing,
}

/// Confirmation returned after `PUT /v1/blobs/{sha256}` stages a blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedBlob {
    /// Verified SHA-256 content digest.
    pub sha256: ContentDigest,
    /// Total verified byte length on disk.
    pub size_bytes: u64,
    /// `true` when an identical staged blob already existed.
    pub already_staged: bool,
}
