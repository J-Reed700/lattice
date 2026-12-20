//! Hub domain types and contracts.

pub mod access;
pub mod audit;
pub mod error;
pub mod ids;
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
    ClientId, InstanceId, InvalidId, InvalidTokenDigest, MemoryId, PassageId, TokenDigest, VaultId,
};
pub use records::{
    Cursor, Degradation, DocumentRef, EvidenceRef, FactKind, FactScope, InvalidCursorError,
    ListPage, Locator, MemoryFact, ParseFactKindError, Passage, PassageQuery, QueryValidationError,
    RecallQuery, SearchPage, SourceRef, SourceText, Validity, DEFAULT_RECALL_LIMIT,
    DEFAULT_REQUEST_TIMEOUT, DEFAULT_SEARCH_LIMIT, MAX_CURSOR_BYTES, MAX_QUERY_CHARS,
    MAX_RECALL_LIMIT, MAX_SEARCH_LIMIT,
};
