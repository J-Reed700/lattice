//! Hub domain types and contracts.

pub mod access;
pub mod audit;
pub mod error;
pub mod ids;
pub mod ingest;
pub mod records;

pub use access::{
    Capability, CapabilityIter, CapabilitySet, Grant, GrantBuilder, GrantError,
    GrantableSensitivity, ParseCapabilityError, ParseGrantableSensitivityError,
    ParseSensitivityError, ParseTrustError, Principal, Provenance, RestrictedNotGrantableError,
    Sensitivity, Trust, VaultSelector,
};
pub use audit::{AuditEntry, AuditOutcome, Audited, DeniedReason};
pub use error::{Denied, ErrorCode, HubError, HubResult};
pub use ids::{
    ClientId, ContentDigest, InstanceId, InvalidContentDigest, InvalidId, InvalidTokenDigest,
    MemoryId, PassageId, TokenDigest, VaultId,
};
pub use ingest::{
    BlobPresence, ImportFilename, ImportMeta, ImportReceipt, ImportRequest, InvalidFilenameError,
    StagedBlob, BLOB_STREAM_BUFFER_BYTES, DEFAULT_MAX_BLOB_BYTES, DEFAULT_STAGING_QUOTA_BYTES,
    DEFAULT_STAGING_TTL_SECS, DEFAULT_UPLOAD_TIMEOUT, MAX_FILENAME_BYTES,
};
pub use records::{
    Cursor, Degradation, DocumentRef, EvidenceRef, FactKind, FactScope, InvalidCursorError,
    ListPage, Locator, MemoryFact, ParseFactKindError, Passage, PassageQuery, QueryValidationError,
    RecallQuery, SearchPage, SourceRef, SourceText, Validity, DEFAULT_RECALL_LIMIT,
    DEFAULT_REQUEST_TIMEOUT, DEFAULT_SEARCH_LIMIT, MAX_CURSOR_BYTES, MAX_QUERY_CHARS,
    MAX_RECALL_LIMIT, MAX_SEARCH_LIMIT,
};
