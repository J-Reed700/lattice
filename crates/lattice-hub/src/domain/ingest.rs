//! Staged blob upload and document import contracts (spoke → hub uplink).

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::ids::{ContentDigest, VaultId};
use super::records::DocumentRef;

/// Default maximum size of a single staged blob upload (256 MiB).
///
/// Bound dictated by disk-exhaustion DoS protection on the hub server (§10).
pub const DEFAULT_MAX_BLOB_BYTES: u64 = 256 * 1024 * 1024;

/// Default total staging directory quota (2 GiB).
///
/// Bound dictated by disk-exhaustion DoS protection against unconsumed staged
/// uploads accumulating on the hub server (§10).
pub const DEFAULT_STAGING_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;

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
    /// Filename contained a character forbidden on Windows/NTFS (`:`, `<`, `>`, `"`, `|`, `?`, `*`).
    #[error("filename cannot contain ':', '<', '>', '\"', '|', '?', or '*'")]
    ForbiddenChar,
    /// Filename ended with `.`.
    #[error("filename cannot end with '.'")]
    TrailingDot,
    /// Filename was `.`, `..`, or did not parse as a single normal path segment.
    #[error("filename must be a single normal path segment and cannot be '.' or '..'")]
    ReservedSegment,
    /// Filename used a Windows reserved device name (e.g. `CON`, `NUL`, `COM1`, `LPT1`).
    #[error("filename cannot use a reserved Windows device name")]
    ReservedDeviceName,
}

/// Returns `true` when `name` matches a Windows reserved DOS device name
/// (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`), case-insensitively,
/// either bare or with any extension (including trailing spaces before the dot).
fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = match name.split_once('.') {
        Some((before_dot, _)) => before_dot,
        None => name,
    }
    .trim_end();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// Validated single-segment filename safe for Content-Addressed Storage paths.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ImportFilename(String);

impl ImportFilename {
    /// Validates a single-segment filename with no traversal, drive prefix,
    /// Windows-forbidden character, reserved device name, or control bytes.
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
        if value.contains([':', '<', '>', '"', '|', '?', '*']) {
            return Err(InvalidFilenameError::ForbiddenChar);
        }
        if value == "." || value == ".." {
            return Err(InvalidFilenameError::ReservedSegment);
        }
        if value.ends_with('.') {
            return Err(InvalidFilenameError::TrailingDot);
        }
        if is_windows_reserved_device_name(&value) {
            return Err(InvalidFilenameError::ReservedDeviceName);
        }
        let mut components = std::path::Path::new(&value).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) {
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
///
/// Origin instance and trust are always stamped server-side (never accepted
/// from untrusted client payloads) to prevent provenance forgery.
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
