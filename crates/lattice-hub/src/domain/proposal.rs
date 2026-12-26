//! Memory write-path proposals, review queue contracts, and pure acceptance rules (§7.1).

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::access::{Grant, Provenance, Trust};
use super::ids::{ClientId, MemoryId, OperationId, ProposalId};
use super::records::{EvidenceRef, FactKind, FactScope, MemoryFact, Validity};

/// Maximum UTF-8 byte length of a proposed or revised memory statement.
///
/// Bound dictated by protocol payload budgets and review-UI readability for
/// untrusted MCP proposals (keeps individual queue cards bounded in memory and
/// prompt context).
pub const MAX_MEMORY_STATEMENT_BYTES: usize = 8_000;

/// Maximum UTF-8 byte length of a revision reason string.
///
/// Bound dictated by protocol and review-UI readability budgets.
pub const MAX_REVISION_REASON_BYTES: usize = 2_000;

/// Maximum number of evidence references attached to a single proposal or revision.
///
/// Bound dictated by protocol payload budgets and per-request provenance lookup cost.
pub const MAX_EVIDENCE_REFS: usize = 32;

/// Lifecycle state of a queued memory proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    /// Awaiting owner review.
    Pending,
    /// Accepted and atomically committed to the memory ledger.
    Accepted,
    /// Declined by the owner.
    Rejected,
}

impl ProposalState {
    /// Canonical lowercase representation used in persistence and APIs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
}

impl fmt::Display for ProposalState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`ProposalState`] label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown proposal state: {0}")]
pub struct ParseProposalStateError(pub String);

impl FromStr for ProposalState {
    type Err = ParseProposalStateError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(Self::Pending),
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            other => Err(ParseProposalStateError(other.to_owned())),
        }
    }
}

/// Error returned when a proposal or revision request violates domain bounds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProposalValidationError {
    /// Memory statement was empty or whitespace-only.
    #[error("memory statement cannot be empty")]
    EmptyStatement,
    /// Memory statement exceeded [`MAX_MEMORY_STATEMENT_BYTES`].
    #[error("memory statement exceeds maximum length of {MAX_MEMORY_STATEMENT_BYTES} bytes")]
    StatementTooLong,
    /// Revision reason exceeded [`MAX_REVISION_REASON_BYTES`].
    #[error("revision reason exceeds maximum length of {MAX_REVISION_REASON_BYTES} bytes")]
    ReasonTooLong,
    /// Proposal carried more than [`MAX_EVIDENCE_REFS`] citations.
    #[error("evidence list exceeds maximum of {MAX_EVIDENCE_REFS} references")]
    TooManyEvidenceRefs,
    /// Temporal validity window was empty or ended before it started.
    #[error("valid_until must be strictly later than valid_from")]
    InvalidValidityRange,
}

fn validate_statement(statement: &str) -> Result<(), ProposalValidationError> {
    if statement.trim().is_empty() {
        return Err(ProposalValidationError::EmptyStatement);
    }
    if statement.len() > MAX_MEMORY_STATEMENT_BYTES {
        return Err(ProposalValidationError::StatementTooLong);
    }
    Ok(())
}

fn validate_evidence(evidence: &[EvidenceRef]) -> Result<(), ProposalValidationError> {
    if evidence.len() > MAX_EVIDENCE_REFS {
        return Err(ProposalValidationError::TooManyEvidenceRefs);
    }
    Ok(())
}

fn validate_validity(validity: &Validity) -> Result<(), ProposalValidationError> {
    if let (Some(from), Some(until)) = (validity.valid_from, validity.valid_until) {
        if until <= from {
            return Err(ProposalValidationError::InvalidValidityRange);
        }
    }
    Ok(())
}

/// Requested change to an existing memory fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RevisionAction {
    /// Replace the fact's statement with corrected text.
    Correct { statement: String },
    /// Retract / forget the fact.
    Forget,
    /// Mark the fact as freshly verified.
    Verify,
}

impl RevisionAction {
    /// Builds a validated [`RevisionAction::Correct`].
    pub fn correct(statement: impl Into<String>) -> Result<Self, ProposalValidationError> {
        let statement = statement.into();
        validate_statement(&statement)?;
        Ok(Self::Correct { statement })
    }

    /// Validates invariants on this revision action.
    pub fn validate(&self) -> Result<(), ProposalValidationError> {
        if let Self::Correct { statement } = self {
            validate_statement(statement)?;
        }
        Ok(())
    }
}

/// Client request to propose a new memory fact (`remember`).
///
/// Origin instance and trust are always stamped server-side to prevent
/// provenance forgery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposeRequest {
    /// Client-scoped idempotency key for safe retries.
    pub operation_id: OperationId,
    /// Natural-language statement of the proposed fact.
    pub statement: String,
    /// Typed ledger category.
    pub kind: FactKind,
    /// Target visibility scope.
    pub scope: FactScope,
    /// Optional temporal validity window.
    pub validity: Validity,
    /// Supporting source citations (trust is always resolved server-side).
    pub evidence: Vec<EvidenceRef>,
}

impl ProposeRequest {
    /// Constructs and validates a [`ProposeRequest`].
    pub fn new(
        operation_id: OperationId,
        statement: impl Into<String>,
        kind: FactKind,
        scope: FactScope,
        validity: Validity,
        evidence: Vec<EvidenceRef>,
    ) -> Result<Self, ProposalValidationError> {
        let req = Self {
            operation_id,
            statement: statement.into(),
            kind,
            scope,
            validity,
            evidence,
        };
        req.validate()?;
        Ok(req)
    }

    /// Validates statement, validity range, and evidence count bounds.
    pub fn validate(&self) -> Result<(), ProposalValidationError> {
        validate_statement(&self.statement)?;
        validate_validity(&self.validity)?;
        validate_evidence(&self.evidence)?;
        Ok(())
    }
}

/// Client request to revise an existing memory fact (`revise`).
///
/// Origin instance and trust are always stamped server-side to prevent
/// provenance forgery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviseRequest {
    /// Client-scoped idempotency key for safe retries.
    pub operation_id: OperationId,
    /// Identifier of the target memory fact (resolved under caller's read scope).
    pub target_memory_id: MemoryId,
    /// Requested revision action.
    pub action: RevisionAction,
    /// Optional explanation shown in the owner's review queue.
    pub reason: Option<String>,
    /// Supporting source citations (trust is always resolved server-side).
    pub evidence: Vec<EvidenceRef>,
}

impl ReviseRequest {
    /// Constructs and validates a [`ReviseRequest`].
    pub fn new(
        operation_id: OperationId,
        target_memory_id: MemoryId,
        action: RevisionAction,
        reason: Option<String>,
        evidence: Vec<EvidenceRef>,
    ) -> Result<Self, ProposalValidationError> {
        let req = Self {
            operation_id,
            target_memory_id,
            action,
            reason,
            evidence,
        };
        req.validate()?;
        Ok(req)
    }

    /// Validates action, optional reason length, and evidence count bounds.
    pub fn validate(&self) -> Result<(), ProposalValidationError> {
        self.action.validate()?;
        if let Some(ref reason) = self.reason {
            if reason.len() > MAX_REVISION_REASON_BYTES {
                return Err(ProposalValidationError::ReasonTooLong);
            }
        }
        validate_evidence(&self.evidence)?;
        Ok(())
    }
}

/// Persisted payload stored inside `hub_proposals.payload_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalPayload {
    /// Proposal to add a new fact to the ledger.
    Remember {
        statement: String,
        #[serde(rename = "fact_kind")]
        kind: FactKind,
        scope: FactScope,
        validity: Validity,
        evidence: Vec<EvidenceRef>,
    },
    /// Proposal to correct, forget, or verify an existing fact.
    Revise {
        target_memory_id: MemoryId,
        target_scope: FactScope,
        action: RevisionAction,
        reason: Option<String>,
        evidence: Vec<EvidenceRef>,
    },
}

/// Proposal record persisted in the owner review queue (`hub_proposals`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// Hub-assigned proposal identifier.
    pub id: ProposalId,
    /// Authenticated client that submitted this proposal.
    pub client_id: ClientId,
    /// Client-scoped idempotency key (`UNIQUE(client_id, operation_id)`).
    pub operation_id: OperationId,
    /// Structured remember or revise payload.
    pub payload: ProposalPayload,
    /// Origin provenance stamped server-side.
    pub provenance: Provenance,
    /// Conservative trust resolved server-side across `evidence`.
    pub evidence_trust: Trust,
    /// Lifecycle state in the review queue.
    pub state: ProposalState,
    /// Timestamp when the proposal was created.
    pub created_at: DateTime<Utc>,
    /// Timestamp when the owner accepted or rejected the proposal.
    pub decided_at: Option<DateTime<Utc>>,
}

/// Auto-accepted memory addition passed to [`crate::ports::MemoryWriter::apply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptedChange {
    /// Authenticated client whose proposal was auto-accepted.
    pub client_id: ClientId,
    /// Client-scoped idempotency key for safe retries on auto-apply (`UNIQUE(client_id, operation_id)`).
    pub operation_id: OperationId,
    /// Natural-language statement of the fact.
    pub statement: String,
    /// Typed ledger category.
    pub kind: FactKind,
    /// Destination space scope (never `Personal` via auto-accept).
    pub scope: FactScope,
    /// Optional temporal validity metadata.
    pub validity: Validity,
    /// Non-empty, trusted supporting citations.
    pub evidence: Vec<EvidenceRef>,
    /// Server-stamped provenance metadata.
    pub provenance: Provenance,
}

/// Result returned by [`crate::ports::ReviewQueue::enqueue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueReceipt {
    /// Identifier of the newly inserted or previously enqueued proposal.
    pub proposal_id: ProposalId,
    /// Current state of that proposal.
    pub state: ProposalState,
    /// `true` when `(client_id, operation_id)` already existed (idempotent retry).
    pub already_existed: bool,
}

/// Result returned by [`crate::ports::ReviewQueue::withdraw`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawReceipt {
    /// Identifier of the targeted proposal.
    pub proposal_id: ProposalId,
    /// Proposal state after the withdraw attempt (`rejected` if withdrawn or
    /// already rejected, `accepted` if the owner already accepted it).
    pub state: ProposalState,
    /// `true` only when this call transitioned a `pending` proposal to `rejected`.
    pub withdrawn: bool,
    /// When `state == ProposalState::Accepted`, the hub memory ID created by
    /// accepting the proposal (if still present), allowing the spoke to follow
    /// up with `revise`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<MemoryId>,
}

/// Reason a proposal was queued for owner review instead of auto-applied (§7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueReason {
    /// `Personal`-scoped facts always require owner approval.
    PersonalScope,
    /// `UserFact` and `Preference` facts always require owner approval.
    SensitiveFactKind,
    /// Proposals without cited evidence cannot bypass review.
    EmptyEvidence,
    /// Cited evidence was not proven to carry [`Trust::Owner`] (only owner-trusted
    /// evidence may bypass review on auto-accept grants; client-supplied imports
    /// and out-of-scope/untrusted refs always queue).
    UntrustedEvidence,
    /// Caller's grant does not enable `auto_accept_pool_memory`.
    AutoAcceptDisabled,
    /// No [`crate::ports::MemoryWriter`] is wired on this hub instance.
    WriterUnavailable,
    /// Revisions to existing memory facts always require owner review.
    RevisionRequiresReview,
}

impl QueueReason {
    /// Canonical lowercase representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PersonalScope => "personal_scope",
            Self::SensitiveFactKind => "sensitive_fact_kind",
            Self::EmptyEvidence => "empty_evidence",
            Self::UntrustedEvidence => "untrusted_evidence",
            Self::AutoAcceptDisabled => "auto_accept_disabled",
            Self::WriterUnavailable => "writer_unavailable",
            Self::RevisionRequiresReview => "revision_requires_review",
        }
    }
}

impl fmt::Display for QueueReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Decision produced by [`AcceptanceRules::decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptanceDecision {
    /// Apply directly to the space memory ledger.
    AutoApply,
    /// Enqueue for owner review with the primary gating reason.
    Queue(QueueReason),
}

/// Pure, table-tested policy deciding whether a proposed fact auto-applies or
/// enters the owner review queue (design doc §7.1).
#[derive(Debug, Clone, Copy, Default)]
pub struct AcceptanceRules;

impl AcceptanceRules {
    /// Creates an [`AcceptanceRules`] evaluator.
    pub const fn new() -> Self {
        Self
    }

    /// Evaluates the exact §7.1 truth table in strict fail-closed order.
    pub fn decide(
        &self,
        grant: &Grant,
        req: &ProposeRequest,
        evidence_trust: Trust,
        has_writer: bool,
    ) -> AcceptanceDecision {
        if matches!(req.scope, FactScope::Personal) {
            return AcceptanceDecision::Queue(QueueReason::PersonalScope);
        }
        if matches!(req.kind, FactKind::UserFact | FactKind::Preference) {
            return AcceptanceDecision::Queue(QueueReason::SensitiveFactKind);
        }
        if req.evidence.is_empty() {
            return AcceptanceDecision::Queue(QueueReason::EmptyEvidence);
        }
        if evidence_trust != Trust::Owner {
            return AcceptanceDecision::Queue(QueueReason::UntrustedEvidence);
        }
        if !grant.auto_accept_pool_memory() {
            return AcceptanceDecision::Queue(QueueReason::AutoAcceptDisabled);
        }
        if !has_writer {
            return AcceptanceDecision::Queue(QueueReason::WriterUnavailable);
        }
        AcceptanceDecision::AutoApply
    }
}

/// Outcome of a `remember` or `revise` hub call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "disposition", rename_all = "snake_case")]
pub enum ProposalDisposition {
    /// Queued in the owner review queue (or returned idempotently on retry).
    Queued {
        proposal_id: ProposalId,
        state: ProposalState,
        already_existed: bool,
    },
    /// Auto-applied directly to the space memory ledger.
    Applied { fact: MemoryFact },
}

/// Response envelope for [`crate::Hub::propose`] and [`crate::Hub::revise`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalReceipt {
    /// Whether the proposal was queued or auto-applied.
    #[serde(flatten)]
    pub disposition: ProposalDisposition,
    /// Primary reason the proposal was queued, if queued.
    pub queue_reason: Option<QueueReason>,
}

impl ProposalReceipt {
    /// Builds a queued receipt.
    pub fn queued(receipt: QueueReceipt, reason: QueueReason) -> Self {
        Self {
            disposition: ProposalDisposition::Queued {
                proposal_id: receipt.proposal_id,
                state: receipt.state,
                already_existed: receipt.already_existed,
            },
            queue_reason: Some(reason),
        }
    }

    /// Builds an idempotent queued receipt replayed when a previously queued
    /// `(client_id, operation_id)` is retried after acceptance rules changed.
    pub fn queued_replay(receipt: QueueReceipt) -> Self {
        Self {
            disposition: ProposalDisposition::Queued {
                proposal_id: receipt.proposal_id,
                state: receipt.state,
                already_existed: true,
            },
            queue_reason: None,
        }
    }

    /// Builds an auto-applied receipt.
    pub fn applied(fact: MemoryFact) -> Self {
        Self {
            disposition: ProposalDisposition::Applied { fact },
            queue_reason: None,
        }
    }
}
