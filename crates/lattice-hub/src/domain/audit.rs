//! Audit record types containing only IDs and outcomes (never content).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::access::Capability;
use super::error::{Denied, HubError};
use super::ids::{ClientId, VaultId};
use super::ingest::{BlobPresence, ImportReceipt, StagedBlob};
use super::proposal::{ProposalDisposition, ProposalReceipt, WithdrawReceipt};
use super::records::{ListPage, MemoryFact, Passage, SearchPage, SourceText};
use super::sync::{ManifestEntry, MemorySyncEntry, MemorySyncPage};

/// Structured reason recorded when policy rejects a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeniedReason {
    /// Caller lacked the required capability.
    MissingCapability { capability: Capability },
    /// Caller had no read ceiling (`None`).
    NoReadAccess,
    /// Caller had no writable vaults.
    NoWriteAccess,
    /// Caller named a vault outside its grant.
    ForbiddenVault { vault: VaultId },
}

impl From<&Denied> for DeniedReason {
    fn from(denied: &Denied) -> Self {
        match denied {
            Denied::MissingCapability(capability) => Self::MissingCapability {
                capability: *capability,
            },
            Denied::NoReadAccess => Self::NoReadAccess,
            Denied::NoWriteAccess => Self::NoWriteAccess,
            Denied::ForbiddenVault(vault) => Self::ForbiddenVault {
                vault: vault.clone(),
            },
        }
    }
}

/// Final outcome of a guarded hub invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AuditOutcome {
    /// Completed successfully.
    Ok,
    /// Rejected by policy before calling the use case.
    Denied(DeniedReason),
    /// Target resource was absent or outside scope.
    NotFound,
    /// Pagination cursor was invalid.
    InvalidCursor,
    /// Query arguments failed protocol validation.
    InvalidQuery,
    /// Requested staged blob was absent.
    BlobNotFound,
    /// Uploaded blob digest did not match the requested SHA-256.
    DigestMismatch,
    /// Uploaded blob exceeded the server's max blob size.
    PayloadTooLarge,
    /// Staging storage quota was exhausted.
    QuotaExceeded,
    /// Optional hub capability was not enabled.
    FeatureDisabled,
    /// Exceeded the configured request deadline.
    TimedOut,
    /// Caller dropped/cancelled the future before completion.
    Cancelled,
    /// Unexpected internal adapter error.
    InternalError,
}

impl From<&Denied> for AuditOutcome {
    fn from(denied: &Denied) -> Self {
        Self::Denied(DeniedReason::from(denied))
    }
}

impl From<&HubError> for AuditOutcome {
    fn from(err: &HubError) -> Self {
        match err {
            HubError::Denied(denied) => Self::from(denied),
            HubError::NotFound => Self::NotFound,
            HubError::InvalidCursor => Self::InvalidCursor,
            HubError::InvalidQuery(_) => Self::InvalidQuery,
            HubError::BlobNotFound => Self::BlobNotFound,
            HubError::DigestMismatch => Self::DigestMismatch,
            HubError::PayloadTooLarge { .. } => Self::PayloadTooLarge,
            HubError::QuotaExceeded => Self::QuotaExceeded,
            HubError::FeatureDisabled => Self::FeatureDisabled,
            HubError::TimedOut => Self::TimedOut,
            HubError::Internal(_) => Self::InternalError,
        }
    }
}

/// Metadata-only audit entry emitted for every hub request.
///
/// Deliberately omits query strings, document contents, and bearer tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// Timestamp when the entry was recorded.
    pub at: DateTime<Utc>,
    /// Authenticated client that issued the request.
    pub client_id: ClientId,
    /// Stable operation name (e.g. `"search"`, `"read"`, `"recall"`).
    pub operation: String,
    /// Final outcome of the operation.
    pub outcome: AuditOutcome,
    /// Identifiers of returned items (empty on failures/denials).
    pub result_ids: Vec<String>,
    /// End-to-end execution latency in milliseconds.
    pub latency_ms: u64,
}

impl AuditEntry {
    /// Builds an audit entry stamped at the caller-supplied UTC timestamp
    /// (keeps `domain/` pure and clock-free).
    pub fn new(
        client_id: ClientId,
        operation: impl Into<String>,
        outcome: AuditOutcome,
        result_ids: Vec<String>,
        latency_ms: u64,
        at: DateTime<Utc>,
    ) -> Self {
        Self {
            at,
            client_id,
            operation: operation.into(),
            outcome,
            result_ids,
            latency_ms,
        }
    }
}

/// Extracts returned item identifiers for the audit log without coupling
/// [`crate::Hub::guarded`] to concrete response structs.
pub trait Audited {
    /// Returns the IDs of items exposed by this response.
    fn audited_ids(&self) -> Vec<String>;
}

impl Audited for Passage {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.id.as_str().to_owned()]
    }
}

impl Audited for SourceText {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.id.as_str().to_owned()]
    }
}

impl Audited for MemoryFact {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.id.as_str().to_owned()]
    }
}

impl<T: Audited> Audited for SearchPage<T> {
    fn audited_ids(&self) -> Vec<String> {
        self.items.iter().flat_map(Audited::audited_ids).collect()
    }
}

impl<T: Audited> Audited for ListPage<T> {
    fn audited_ids(&self) -> Vec<String> {
        self.items.iter().flat_map(Audited::audited_ids).collect()
    }
}

impl Audited for ImportReceipt {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.document.id.clone()]
    }
}

impl Audited for BlobPresence {
    fn audited_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

impl Audited for StagedBlob {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.sha256.to_hex()]
    }
}

impl Audited for ProposalReceipt {
    fn audited_ids(&self) -> Vec<String> {
        match &self.disposition {
            ProposalDisposition::Queued { proposal_id, .. } => {
                vec![proposal_id.as_str().to_owned()]
            }
            ProposalDisposition::Applied { fact } => vec![fact.id.as_str().to_owned()],
        }
    }
}

impl Audited for WithdrawReceipt {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.proposal_id.as_str().to_owned()]
    }
}

impl Audited for ManifestEntry {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.document_id.clone()]
    }
}

impl Audited for MemorySyncEntry {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.id.as_str().to_owned()]
    }
}

impl Audited for MemorySyncPage {
    fn audited_ids(&self) -> Vec<String> {
        self.items.iter().flat_map(Audited::audited_ids).collect()
    }
}
