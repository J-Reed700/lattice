//! Single-responsibility hub use cases.
//!
//! Each use case accepts only a [`Permit<A>`] minted by [`crate::Policy`],
//! making unauthorized invocation unrepresentable at compile time.

use std::sync::Arc;

use chrono::Utc;

use crate::domain::{
    AcceptanceDecision, AcceptanceRules, AcceptedChange, BlobDownload, BlobPresence, ContentDigest,
    Cursor, Denied, FactScope, HubError, HubResult, ImportReceipt, ImportRequest, InstanceId,
    ListPage, ManifestEntry, ManifestQuery, MemoryFact, Passage, PassageQuery, Proposal,
    ProposalId, ProposalPayload, ProposalReceipt, ProposalState, ProposeRequest, Provenance,
    QueryValidationError, QueueReason, RecallQuery, ReviseRequest, SearchPage, SourceRef,
    SourceText, StagedBlob, Trust,
};
use crate::policy::{EffectiveScope, Import, Permit, Propose, Read, Recall, Revise, Search};
use crate::ports::{
    BlobReader, BlobStaging, BlobStream, DocumentManifest, Ingestor, MemoryRecall, MemoryWriter,
    PassageSearch, ProvenanceLookup, ReviewQueue, SourceReader,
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
        permit: Permit<Import>,
        sha256: &ContentDigest,
    ) -> HubResult<BlobPresence> {
        self.staging
            .exists_for_scope(sha256, permit.client(), permit.scope())
            .await
    }

    /// Streams and verifies an uploaded blob under `permit`.
    pub async fn stage(
        &self,
        permit: Permit<Import>,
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
}

impl ProposeMemory {
    /// Wires proposal handling to the review queue, optional writer, and provenance lookup.
    pub fn new(
        queue: Arc<dyn ReviewQueue>,
        writer: Option<Arc<dyn MemoryWriter>>,
        provenance: Arc<dyn ProvenanceLookup>,
        rules: AcceptanceRules,
        hub_instance: InstanceId,
    ) -> Self {
        Self {
            queue,
            writer,
            provenance,
            rules,
            hub_instance,
        }
    }

    /// Validates, checks write scope for `Personal`, resolves evidence trust
    /// server-side, and either auto-applies or queues the proposal.
    pub async fn run(
        &self,
        permit: Permit<Propose>,
        req: ProposeRequest,
    ) -> HubResult<ProposalReceipt> {
        req.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;

        // Space-restricted clients cannot write global personal memories.
        if matches!(req.scope, FactScope::Personal) && !permit.scope().vaults().is_all() {
            return Err(HubError::Denied(Denied::NoWriteAccess));
        }

        let evidence_trust = if req.evidence.is_empty() {
            Trust::Untrusted
        } else {
            match EffectiveScope::from_grant_read(permit.principal().grant()) {
                Some(read_scope) => self.provenance.trust_of(&req.evidence, &read_scope).await?,
                // Write-only clients cannot inspect library provenance; fail closed.
                None => Trust::Untrusted,
            }
        };

        let provenance = Provenance {
            instance: req
                .origin_instance
                .clone()
                .unwrap_or_else(|| self.hub_instance.clone()),
            client: Some(permit.client().clone()),
            trust: Trust::Client,
            observed_at: Utc::now(),
        };

        let decision = self.rules.decide(
            permit.principal().grant(),
            &req,
            evidence_trust,
            self.writer.is_some(),
        );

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
                id: ProposalId::generate(),
                client_id: permit.client().clone(),
                operation_id: req.operation_id,
                payload: ProposalPayload::Remember {
                    statement: req.statement,
                    kind: req.kind,
                    scope: req.scope,
                    validity: req.validity,
                    evidence: req.evidence,
                },
                provenance,
                evidence_trust,
                state: ProposalState::Pending,
                created_at: Utc::now(),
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
}

impl ReviseMemory {
    /// Wires revision handling to recall, review queue, and provenance lookup.
    pub fn new(
        recall: Arc<dyn MemoryRecall>,
        queue: Arc<dyn ReviewQueue>,
        provenance: Arc<dyn ProvenanceLookup>,
        hub_instance: InstanceId,
    ) -> Self {
        Self {
            recall,
            queue,
            provenance,
            hub_instance,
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

        let read_scope = EffectiveScope::from_grant_read(permit.principal().grant())
            .ok_or(HubError::Denied(Denied::NoReadAccess))?;

        let Some(target) = self
            .recall
            .get_by_id(&req.target_memory_id, &read_scope)
            .await?
        else {
            return Err(HubError::NotFound);
        };

        // Target is already visible in read scope, so checking write scope here
        // leaks no hidden existence information.
        match &target.scope {
            FactScope::Personal => {
                if !permit.scope().vaults().is_all() {
                    return Err(HubError::Denied(Denied::NoWriteAccess));
                }
            }
            FactScope::Space(vault_id) => {
                if !permit.scope().vaults().contains(vault_id) {
                    return Err(HubError::Denied(Denied::ForbiddenVault(vault_id.clone())));
                }
            }
        }

        let evidence_trust = if req.evidence.is_empty() {
            Trust::Untrusted
        } else {
            self.provenance.trust_of(&req.evidence, &read_scope).await?
        };

        let provenance = Provenance {
            instance: req
                .origin_instance
                .clone()
                .unwrap_or_else(|| self.hub_instance.clone()),
            client: Some(permit.client().clone()),
            trust: Trust::Client,
            observed_at: Utc::now(),
        };

        let receipt = self
            .queue
            .enqueue(Proposal {
                id: ProposalId::generate(),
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
                created_at: Utc::now(),
                decided_at: None,
            })
            .await?;

        Ok(ProposalReceipt::queued(
            receipt,
            QueueReason::RevisionRequiresReview,
        ))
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
        permit: Permit<Read>,
        query: &ManifestQuery,
    ) -> HubResult<ListPage<ManifestEntry>> {
        query
            .validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.manifest.list_documents(query, permit.scope()).await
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
        permit: Permit<Read>,
        sha256: &ContentDigest,
    ) -> HubResult<BlobDownload> {
        self.reader.open_blob(sha256, permit.scope()).await
    }
}
