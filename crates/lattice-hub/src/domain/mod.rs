//! Hub domain types and contracts.

pub mod access;
pub mod audit;
pub mod error;
pub mod ids;
pub mod ingest;
pub mod preview;
pub mod proposal;
pub mod records;
pub mod sync;

pub use access::{
    Capability, CapabilityIter, CapabilitySet, Grant, GrantBuilder, GrantError,
    GrantableSensitivity, ParseCapabilityError, ParseGrantableSensitivityError,
    ParseSensitivityError, ParseTrustError, Principal, Provenance, RestrictedNotGrantableError,
    Sensitivity, Trust, VaultSelector,
};
pub use audit::{AuditEntry, AuditOutcome, Audited, DeniedReason};
pub use error::{Denied, ErrorCode, HubError, HubResult};
pub use ids::{
    ClientId, ContentDigest, InstanceId, InvalidContentDigest, InvalidId, InvalidOperationId,
    InvalidTokenDigest, MemoryId, OperationId, PassageId, ProposalId, TokenDigest, VaultId,
    MAX_OPERATION_ID_BYTES,
};
pub use ingest::{
    BlobPresence, ImportFilename, ImportMeta, ImportReceipt, ImportRequest, InvalidFilenameError,
    StagedBlob, DEFAULT_MAX_BLOB_BYTES, DEFAULT_STAGING_QUOTA_BYTES, DEFAULT_UPLOAD_TIMEOUT,
    MAX_FILENAME_BYTES,
};
pub use preview::{
    AccessBlockReason, AuditOutcomeClass, ClientMemoryVisibility, ClientRef, CoFiledSpaces,
    MemoryExposure, MemoryVisibilityTarget, SensitivityChangeImpact, SpaceReach,
    VaultAccessVerdict, VaultMeta,
};
pub use proposal::{
    AcceptanceDecision, AcceptanceRules, AcceptedChange, ParseProposalStateError, Proposal,
    ProposalDisposition, ProposalPayload, ProposalReceipt, ProposalState, ProposalValidationError,
    ProposeRequest, QueueReason, QueueReceipt, ReviseRequest, RevisionAction, WithdrawReceipt,
    MAX_EVIDENCE_REFS, MAX_MEMORY_STATEMENT_BYTES, MAX_REVISION_REASON_BYTES,
};
pub use records::{
    Cursor, Degradation, DocumentRef, EvidenceRef, FactKind, FactScope, InvalidCursorError,
    ListPage, Locator, MemoryFact, ParseFactKindError, Passage, PassageQuery, QueryValidationError,
    RecallQuery, SearchPage, SourceRef, SourceText, Validity, DEFAULT_RECALL_LIMIT,
    DEFAULT_REQUEST_TIMEOUT, DEFAULT_SEARCH_LIMIT, MAX_CURSOR_BYTES, MAX_QUERY_CHARS,
    MAX_RECALL_LIMIT, MAX_SEARCH_LIMIT,
};
pub use sync::{
    ManifestEntry, ManifestQuery, MemorySyncEntry, MemorySyncPage, MemorySyncQuery,
    MemorySyncScopeSummary, MemorySyncStatus, ParseMemorySyncStatusError, VaultSummary,
    DEFAULT_MANIFEST_LIMIT, DEFAULT_MEMORY_SYNC_LIMIT, MAX_MANIFEST_LIMIT, MAX_MEMORY_SYNC_LIMIT,
};
