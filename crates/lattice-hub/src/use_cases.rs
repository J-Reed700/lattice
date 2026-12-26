//! Single-responsibility hub use cases.
//!
//! Each use case accepts only a [`Permit<A>`] minted by [`crate::Policy`],
//! making unauthorized invocation unrepresentable at compile time.

use std::sync::Arc;

use crate::domain::{
    AcceptanceDecision, AcceptanceRules, AcceptedChange, BlobPresence, ContentDigest, Cursor,
    Denied, HubError, HubResult, ImportReceipt, ImportRequest, InstanceId, ListPage, ManifestEntry,
    ManifestQuery, MemoryFact, MemorySyncPage, MemorySyncQuery, Passage, PassageQuery, Proposal,
    ProposalId, ProposalPayload, ProposalReceipt, ProposalState, ProposeRequest, Provenance,
    QueryValidationError, QueueReason, RecallQuery, ReviseRequest, SearchPage, SourceRef,
    SourceText, StagedBlob, Trust, WithdrawReceipt,
};
use crate::policy::{Import, Permit, Propose, Read, Recall, Revise, Search, Stage, Sync, Withdraw};
use crate::ports::{
    BlobDownload, BlobReader, BlobStaging, BlobStream, Clock, DocumentManifest, IdGenerator,
    Ingestor, MemoryRecall, MemorySyncFeed, MemoryWriter, PassageSearch, ProvenanceLookup,
    ReviewQueue, SourceReader,
};

/// Executes scoped hybrid passage search.
pub struct SearchKnowledge {
    search: Arc<dyn PassageSearch>,
}

impl SearchKnowledge {
    /// Wires the search use case to a [`PassageSearch`] port.
    pub fn new(search: Arc<dyn PassageSearch>) -> Self {
        Self { search }
    }

    /// Validates query bounds and delegates to the search port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Search>,
        q: &PassageQuery,
    ) -> HubResult<SearchPage<Passage>> {
        q.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.search.search(q, permit.scope()).await
    }
}

/// Reads full source text by passage or document identifier.
pub struct ReadSource {
    reader: Arc<dyn SourceReader>,
}

impl ReadSource {
    /// Wires the read use case to a [`SourceReader`] port.
    pub fn new(reader: Arc<dyn SourceReader>) -> Self {
        Self { reader }
    }

    /// Validates the source reference and delegates to the reader port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Read>,
        at: &SourceRef,
        cursor: Option<&Cursor>,
    ) -> HubResult<ListPage<SourceText>> {
        if let SourceRef::Document { id } = at {
            if id.trim().is_empty() {
                return Err(HubError::InvalidQuery(
                    QueryValidationError::EmptyDocumentId.to_string(),
                ));
            }
        }
        self.reader.read(at, cursor, permit.scope()).await
    }
}

/// Recalls remembered facts with deterministic keyset pagination.
pub struct RecallMemory {
    recall: Arc<dyn MemoryRecall>,
}

impl RecallMemory {
    /// Wires the recall use case to a [`MemoryRecall`] port.
    pub fn new(recall: Arc<dyn MemoryRecall>) -> Self {
        Self { recall }
    }

    /// Validates query bounds and delegates to the recall port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Recall>,
        q: &RecallQuery,
    ) -> HubResult<ListPage<MemoryFact>> {
        q.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.recall.recall(q, permit.scope()).await
    }
}

/// Checks visibility and stages binary blobs prior to document import.
pub struct StageBlob {
    staging: Arc<dyn BlobStaging>,
}

impl StageBlob {
    /// Wires blob staging to a [`BlobStaging`] port.
    pub fn new(staging: Arc<dyn BlobStaging>) -> Self {
        Self { staging }
    }

    /// Checks scoped blob presence under `permit`.
    pub async fn check(
        &self,
        permit: Permit<Stage>,
        sha256: &ContentDigest,
    ) -> HubResult<BlobPresence> {
        self.staging
            .exists_for_scope(sha256, permit.client(), permit.scope())
            .await
    }

    /// Streams and verifies an uploaded blob under `permit`.
    pub async fn stage(
        &self,
        permit: Permit<Stage>,
        sha256: &ContentDigest,
        stream: BlobStream,
    ) -> HubResult<StagedBlob> {
        self.staging.stage(sha256, permit.client(), stream).await
    }
}

/// Adopts staged blobs into the hub's library.
pub struct ImportDocument {
    ingestor: Arc<dyn Ingestor>,
}

impl ImportDocument {
    /// Wires document import to an [`Ingestor`] port.
    pub fn new(ingestor: Arc<dyn Ingestor>) -> Self {
        Self { ingestor }
    }

    /// Delegates adoption of `req` to the ingestor port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Import>,
        req: ImportRequest,
    ) -> HubResult<ImportReceipt> {
        self.ingestor
            .import(permit.client(), permit.scope(), req)
            .await
    }
}

/// Proposes a new memory fact, resolving evidence trust server-side and
/// applying [`AcceptanceRules`] (§7.1).
pub struct ProposeMemory {
    queue: Arc<dyn ReviewQueue>,
    writer: Option<Arc<dyn MemoryWriter>>,
    provenance: Arc<dyn ProvenanceLookup>,
    rules: AcceptanceRules,
    hub_instance: InstanceId,
    clock: Arc<dyn Clock>,
    id_gen: Arc<dyn IdGenerator>,
}

impl ProposeMemory {
    /// Wires proposal handling to the review queue, optional writer, provenance lookup, clock, and ID generator.
    pub fn new(
        queue: Arc<dyn ReviewQueue>,
        writer: Option<Arc<dyn MemoryWriter>>,
        provenance: Arc<dyn ProvenanceLookup>,
        rules: AcceptanceRules,
        hub_instance: InstanceId,
        clock: Arc<dyn Clock>,
        id_gen: Arc<dyn IdGenerator>,
    ) -> Self {
        Self {
            queue,
            writer,
            provenance,
            rules,
            hub_instance,
            clock,
            id_gen,
        }
    }

    /// Validates, resolves evidence trust server-side, and either auto-applies
    /// or queues the proposal.
    pub async fn run(
        &self,
        permit: Permit<Propose>,
        req: ProposeRequest,
    ) -> HubResult<ProposalReceipt> {
        req.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;

        let evidence_trust = if req.evidence.is_empty() {
            Trust::Untrusted
        } else {
            match permit.read_scope() {
                Some(read_scope) => self.provenance.trust_of(&req.evidence, read_scope).await?,
                // Write-only clients cannot inspect library provenance; fail closed.
                None => Trust::Untrusted,
            }
        };

        let now = self.clock.now();
        let provenance = Provenance {
            instance: self.hub_instance.clone(),
            client: Some(permit.client().clone()),
            trust: Trust::Client,
            observed_at: now,
        };

        let decision = self.rules.decide(
            permit.principal().grant(),
            &req,
            evidence_trust,
            self.writer.is_some(),
        );

        let expected_payload = ProposalPayload::Remember {
            statement: req.statement.clone(),
            kind: req.kind,
            scope: req.scope.clone(),
            validity: req.validity.clone(),
            evidence: req.evidence.clone(),
        };

        // Cross-path idempotency: check both the review queue (`hub_proposals`)
        // and the applied-memory origin table (`hub_memory_origins`) on
        // `(client_id, operation_id)` so a retry after grant/trust changes
        // never crosses paths and creates a duplicate.
        if let Some((existing_receipt, existing_payload)) = self
            .queue
            .lookup_by_operation(permit.client(), &req.operation_id)
            .await?
        {
            if existing_payload != expected_payload {
                return Err(HubError::InvalidQuery(
                    "operation_id was already used with a different payload".into(),
                ));
            }
            return Ok(match decision {
                AcceptanceDecision::Queue(reason) => {
                    ProposalReceipt::queued(existing_receipt, reason)
                }
                AcceptanceDecision::AutoApply => ProposalReceipt::queued_replay(existing_receipt),
            });
        }

        if let Some(writer) = self.writer.as_ref() {
            if let Some(existing_fact) = writer
                .lookup_by_operation(permit.client(), &req.operation_id)
                .await?
            {
                if existing_fact.statement.trim() != req.statement.trim()
                    || existing_fact.kind != req.kind
                    || existing_fact.scope != req.scope
                    || existing_fact.validity.valid_from != req.validity.valid_from
                    || existing_fact.validity.valid_until != req.validity.valid_until
                {
                    return Err(HubError::InvalidQuery(
                        "operation_id was already used with a different payload".into(),
                    ));
                }
                return Ok(ProposalReceipt::applied(existing_fact));
            }
        }

        let queue_reason = match (decision, self.writer.as_ref()) {
            (AcceptanceDecision::AutoApply, Some(writer)) => {
                let change = AcceptedChange {
                    client_id: permit.client().clone(),
                    operation_id: req.operation_id,
                    statement: req.statement,
                    kind: req.kind,
                    scope: req.scope,
                    validity: req.validity,
                    evidence: req.evidence,
                    provenance,
                };
                let fact = writer.apply(change).await?;
                return Ok(ProposalReceipt::applied(fact));
            }
            (AcceptanceDecision::AutoApply, None) => QueueReason::WriterUnavailable,
            (AcceptanceDecision::Queue(reason), _) => reason,
        };

        let receipt = self
            .queue
            .enqueue(Proposal {
                id: self.id_gen.next_proposal_id(),
                client_id: permit.client().clone(),
                operation_id: req.operation_id,
                payload: expected_payload,
                provenance,
                evidence_trust,
                state: ProposalState::Pending,
                created_at: now,
                decided_at: None,
            })
            .await?;
        Ok(ProposalReceipt::queued(receipt, queue_reason))
    }
}

/// Queues a revision (`correct` / `forget` / `verify`) to an existing memory
/// fact after verifying read visibility (no ID existence oracle) and write
/// scope authorization.
pub struct ReviseMemory {
    recall: Arc<dyn MemoryRecall>,
    queue: Arc<dyn ReviewQueue>,
    provenance: Arc<dyn ProvenanceLookup>,
    hub_instance: InstanceId,
    clock: Arc<dyn Clock>,
    id_gen: Arc<dyn IdGenerator>,
}

impl ReviseMemory {
    /// Wires revision handling to recall, review queue, provenance lookup, clock, and ID generator.
    pub fn new(
        recall: Arc<dyn MemoryRecall>,
        queue: Arc<dyn ReviewQueue>,
        provenance: Arc<dyn ProvenanceLookup>,
        hub_instance: InstanceId,
        clock: Arc<dyn Clock>,
        id_gen: Arc<dyn IdGenerator>,
    ) -> Self {
        Self {
            recall,
            queue,
            provenance,
            hub_instance,
            clock,
            id_gen,
        }
    }

    /// Resolves `target_memory_id` strictly within the caller's read scope,
    /// checks write permission for the target's scope, resolves evidence trust
    /// server-side, and queues the revision for owner review.
    pub async fn run(
        &self,
        permit: Permit<Revise>,
        req: ReviseRequest,
    ) -> HubResult<ProposalReceipt> {
        req.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;

        let read_scope = permit
            .read_scope()
            .ok_or(HubError::Denied(Denied::NoReadAccess))?;

        let Some(target) = self
            .recall
            .get_by_id(&req.target_memory_id, read_scope)
            .await?
        else {
            return Err(HubError::NotFound);
        };

        permit
            .authorize_target(&target.scope)
            .map_err(HubError::Denied)?;

        let evidence_trust = if req.evidence.is_empty() {
            Trust::Untrusted
        } else {
            self.provenance.trust_of(&req.evidence, read_scope).await?
        };

        let now = self.clock.now();
        let provenance = Provenance {
            instance: self.hub_instance.clone(),
            client: Some(permit.client().clone()),
            trust: Trust::Client,
            observed_at: now,
        };

        let receipt = self
            .queue
            .enqueue(Proposal {
                id: self.id_gen.next_proposal_id(),
                client_id: permit.client().clone(),
                operation_id: req.operation_id,
                payload: ProposalPayload::Revise {
                    target_memory_id: req.target_memory_id,
                    target_scope: target.scope,
                    action: req.action,
                    reason: req.reason,
                    evidence: req.evidence,
                },
                provenance,
                evidence_trust,
                state: ProposalState::Pending,
                created_at: now,
                decided_at: None,
            })
            .await?;

        Ok(ProposalReceipt::queued(
            receipt,
            QueueReason::RevisionRequiresReview,
        ))
    }
}

/// Atomically withdraws a pending proposal owned by the authenticated caller.
pub struct WithdrawProposal {
    queue: Arc<dyn ReviewQueue>,
}

impl WithdrawProposal {
    /// Wires proposal withdrawal to a [`ReviewQueue`] port.
    pub fn new(queue: Arc<dyn ReviewQueue>) -> Self {
        Self { queue }
    }

    /// Withdraws `proposal_id` if owned by `permit.client()`.
    pub async fn run(
        &self,
        permit: Permit<Withdraw>,
        proposal_id: &ProposalId,
    ) -> HubResult<WithdrawReceipt> {
        self.queue.withdraw(permit.client(), proposal_id).await
    }
}

/// Lists readable library documents for deterministic hub → local pull sync.
pub struct ListManifest {
    manifest: Arc<dyn DocumentManifest>,
}

impl ListManifest {
    /// Wires manifest pagination to a [`DocumentManifest`] port.
    pub fn new(manifest: Arc<dyn DocumentManifest>) -> Self {
        Self { manifest }
    }

    /// Validates query bounds and lists documents visible under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Sync>,
        query: &ManifestQuery,
    ) -> HubResult<ListPage<ManifestEntry>> {
        query
            .validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.manifest.list_documents(query, permit.scope()).await
    }
}

/// Lists readable memory entries (including explicit tombstones) for pull sync.
pub struct ListMemorySync {
    feed: Arc<dyn MemorySyncFeed>,
}

impl ListMemorySync {
    /// Wires memory sync pagination to a [`MemorySyncFeed`] port.
    pub fn new(feed: Arc<dyn MemorySyncFeed>) -> Self {
        Self { feed }
    }

    /// Validates query bounds and lists memory entries visible under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Sync>,
        query: &MemorySyncQuery,
    ) -> HubResult<MemorySyncPage> {
        query
            .validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.feed
            .list_memory_sync(query, permit.scope(), permit.client())
            .await
    }
}

/// Streams a library document blob for hub → local pull sync.
pub struct DownloadBlob {
    reader: Arc<dyn BlobReader>,
}

impl DownloadBlob {
    /// Wires blob downloads to a [`BlobReader`] port.
    pub fn new(reader: Arc<dyn BlobReader>) -> Self {
        Self { reader }
    }

    /// Opens a scoped streaming download for `sha256` under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Sync>,
        sha256: &ContentDigest,
    ) -> HubResult<BlobDownload> {
        self.reader.open_blob(sha256, permit.scope()).await
    }
}
