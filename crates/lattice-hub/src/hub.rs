//! The [`Hub`] façade, cohesive capability port bundles, [`HubBuilder`], and
//! the single cross-cutting execution guard.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::{
    AcceptanceRules, AuditEntry, AuditOutcome, Audited, BlobPresence, ClientId, ContentDigest,
    Cursor, HubError, HubResult, ImportReceipt, ImportRequest, InstanceId, ListPage, ManifestEntry,
    ManifestQuery, MemoryFact, MemorySyncPage, MemorySyncQuery, Passage, PassageQuery, Principal,
    ProposalId, ProposalReceipt, ProposeRequest, RecallQuery, ReviseRequest, SearchPage, SourceRef,
    SourceText, StagedBlob, VaultSelector, WithdrawReceipt, DEFAULT_REQUEST_TIMEOUT,
    DEFAULT_UPLOAD_TIMEOUT,
};
use crate::policy::{
    Action, Import, ImportTarget, Permit, Policy, Propose, Read, Recall, Revise, Search, Stage,
    Sync, Withdraw,
};
use crate::ports::{
    AuditLog, BlobDownload, BlobReader, BlobStaging, BlobStream, Clock, DocumentManifest,
    IdGenerator, Ingestor, MemoryRecall, MemorySyncFeed, MemoryWriter, PassageSearch,
    ProvenanceLookup, ReviewQueue, SourceReader, SystemClock, UuidGenerator,
};
use crate::use_cases::{
    DownloadBlob, ImportDocument, ListManifest, ListMemorySync, ProposeMemory, ReadSource,
    RecallMemory, ReviseMemory, SearchKnowledge, StageBlob, WithdrawProposal,
};

/// Runtime settings for [`Hub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubSettings {
    /// Deadline applied to query/read/recall/import/manifest/memory-sync calls
    /// so stalled operations release worker tasks promptly.
    pub request_timeout: Duration,
    /// Deadline applied to streaming blob uploads and downloads (separate from
    /// `request_timeout` so large legitimate transfers are not aborted early).
    pub upload_timeout: Duration,
}

impl Default for HubSettings {
    fn default() -> Self {
        Self {
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
        }
    }
}

/// Core read ports required by every hub deployment.
pub struct ReadPorts {
    pub search: Arc<dyn PassageSearch>,
    pub reader: Arc<dyn SourceReader>,
    pub recall: Arc<dyn MemoryRecall>,
}

/// Optional spoke → hub document uplink ports (`HEAD`/`PUT /v1/blobs` + `import`).
pub struct UplinkPorts {
    pub staging: Arc<dyn BlobStaging>,
    pub ingestor: Arc<dyn Ingestor>,
}

/// Optional memory write ports (`remember` + `revise` + optional auto-apply writer).
pub struct MemoryWritePorts {
    pub queue: Arc<dyn ReviewQueue>,
    pub provenance: Arc<dyn ProvenanceLookup>,
    pub writer: Option<Arc<dyn MemoryWriter>>,
}

/// Optional hub → local pull-sync ports (`GET /v1/sync/{documents,memories}` + `GET /v1/blobs`).
pub struct SyncPorts {
    pub manifest: Arc<dyn DocumentManifest>,
    pub memory_feed: Arc<dyn MemorySyncFeed>,
    pub blobs: Arc<dyn BlobReader>,
}

struct UplinkWiring {
    staging: Arc<StageBlob>,
    ingestor: Arc<ImportDocument>,
}

struct MemoryWriteWiring {
    propose: Arc<ProposeMemory>,
    revise: Arc<ReviseMemory>,
    withdraw: Arc<WithdrawProposal>,
}

struct SyncWiring {
    manifest: Arc<ListManifest>,
    memory_feed: Arc<ListMemorySync>,
    blobs: Arc<DownloadBlob>,
}

/// Builder assembling a [`Hub`] from cohesive capability port bundles.
pub struct HubBuilder {
    read: ReadPorts,
    audit: Arc<dyn AuditLog>,
    settings: HubSettings,
    instance_id: InstanceId,
    clock: Arc<dyn Clock>,
    id_gen: Arc<dyn IdGenerator>,
    uplink: Option<UplinkPorts>,
    memory_writes: Option<MemoryWritePorts>,
    sync: Option<SyncPorts>,
}

impl HubBuilder {
    /// Sets runtime deadlines (defaults to [`HubSettings::default`]).
    pub fn settings(mut self, settings: HubSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Overrides the wall clock (defaults to [`SystemClock`]).
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Overrides the identifier generator (defaults to [`UuidGenerator`]).
    pub fn id_generator(mut self, id_gen: Arc<dyn IdGenerator>) -> Self {
        self.id_gen = id_gen;
        self
    }

    /// Enables spoke → hub blob staging and document import.
    pub fn with_uplink(mut self, ports: UplinkPorts) -> Self {
        self.uplink = Some(ports);
        self
    }

    /// Enables memory proposals (`remember`) and revisions (`revise`).
    pub fn with_memory_writes(mut self, ports: MemoryWritePorts) -> Self {
        self.memory_writes = Some(ports);
        self
    }

    /// Enables hub → local pull sync (document manifest, memory sync feed, blob download).
    pub fn with_sync(mut self, ports: SyncPorts) -> Self {
        self.sync = Some(ports);
        self
    }

    /// Finalizes the [`Hub`] façade.
    pub fn build(self) -> Hub {
        let recall_port = self.read.recall;
        let hub_instance = self.instance_id;
        let clock = self.clock;
        let id_gen = self.id_gen;
        let memory_write = self.memory_writes.map(|ports| {
            let propose = Arc::new(ProposeMemory::new(
                Arc::clone(&ports.queue),
                ports.writer,
                Arc::clone(&ports.provenance),
                AcceptanceRules::new(),
                hub_instance.clone(),
                Arc::clone(&clock),
                Arc::clone(&id_gen),
            ));
            let revise = Arc::new(ReviseMemory::new(
                Arc::clone(&recall_port),
                Arc::clone(&ports.queue),
                ports.provenance,
                hub_instance.clone(),
                Arc::clone(&clock),
                id_gen,
            ));
            let withdraw = Arc::new(WithdrawProposal::new(ports.queue));
            Arc::new(MemoryWriteWiring {
                propose,
                revise,
                withdraw,
            })
        });

        Hub {
            policy: Policy::new(),
            search: Arc::new(SearchKnowledge::new(self.read.search)),
            read: Arc::new(ReadSource::new(self.read.reader)),
            recall: Arc::new(RecallMemory::new(recall_port)),
            uplink: self.uplink.map(|ports| {
                Arc::new(UplinkWiring {
                    staging: Arc::new(StageBlob::new(ports.staging)),
                    ingestor: Arc::new(ImportDocument::new(ports.ingestor)),
                })
            }),
            memory_write,
            sync: self.sync.map(|ports| {
                Arc::new(SyncWiring {
                    manifest: Arc::new(ListManifest::new(ports.manifest)),
                    memory_feed: Arc::new(ListMemorySync::new(ports.memory_feed)),
                    blobs: Arc::new(DownloadBlob::new(ports.blobs)),
                })
            }),
            hub_instance,
            clock,
            audit: self.audit,
            settings: self.settings,
        }
    }
}

/// The operations a hub offers one principal: those it is wired for and the
/// principal's grant could permit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvailableOperations {
    pub search: bool,
    pub read: bool,
    pub recall: bool,
    pub import: bool,
    pub propose: bool,
    pub revise: bool,
}

/// Cheaply cloneable façade exposing memory hub operations.
///
/// Holds no lock across `.await`. Every public method funnels through
/// [`Hub::guarded_with_timeout`], enforcing policy checks, deadlines, and
/// audit logging (including synchronous cancellation auditing via `Drop`).
#[derive(Clone)]
pub struct Hub {
    policy: Policy,
    search: Arc<SearchKnowledge>,
    read: Arc<ReadSource>,
    recall: Arc<RecallMemory>,
    uplink: Option<Arc<UplinkWiring>>,
    memory_write: Option<Arc<MemoryWriteWiring>>,
    sync: Option<Arc<SyncWiring>>,
    hub_instance: InstanceId,
    clock: Arc<dyn Clock>,
    audit: Arc<dyn AuditLog>,
    settings: HubSettings,
}

impl Hub {
    /// Starts building a [`Hub`] from its explicit stable [`InstanceId`],
    /// required read ports, and audit sink.
    pub fn builder(
        instance_id: InstanceId,
        read: ReadPorts,
        audit: Arc<dyn AuditLog>,
    ) -> HubBuilder {
        HubBuilder {
            read,
            audit,
            settings: HubSettings::default(),
            instance_id,
            clock: Arc::new(SystemClock),
            id_gen: Arc::new(UuidGenerator),
            uplink: None,
            memory_writes: None,
            sync: None,
        }
    }

    /// Returns the hub's stable [`InstanceId`].
    pub fn instance_id(&self) -> &InstanceId {
        &self.hub_instance
    }

    /// Returns the hub's runtime timeout settings.
    pub fn settings(&self) -> HubSettings {
        self.settings
    }

    /// Returns `true` if document import is configured on this hub.
    pub fn supports_import(&self) -> bool {
        self.uplink.is_some()
    }

    /// Returns `true` if staged blob upload/check routes are configured on this hub.
    pub fn supports_blob_staging(&self) -> bool {
        self.uplink.is_some()
    }

    /// Returns `true` if memory proposals (`remember`) are configured on this hub.
    pub fn supports_remember(&self) -> bool {
        self.memory_write.is_some()
    }

    /// Returns `true` if memory revisions (`revise`) are configured on this hub.
    pub fn supports_revise(&self) -> bool {
        self.memory_write.is_some()
    }

    /// Returns `true` if hub → local pull sync (manifest, memory feed, blob download)
    /// is configured on this hub.
    pub fn supports_pull_sync(&self) -> bool {
        self.sync.is_some()
    }

    /// What to offer `who`. Every call is still authorized when it is made.
    pub fn available_to(&self, who: &Principal) -> AvailableOperations {
        AvailableOperations {
            search: self.policy.could_permit::<Search>(who),
            read: self.policy.could_permit::<Read>(who),
            recall: self.policy.could_permit::<Recall>(who),
            import: self.supports_import() && self.policy.could_permit::<Import>(who),
            propose: self.supports_remember() && self.policy.could_permit::<Propose>(who),
            revise: self.supports_revise() && self.policy.could_permit::<Revise>(who),
        }
    }

    /// Searches passages across `q.vaults` under `who`'s grant.
    pub async fn search(&self, who: &Principal, q: PassageQuery) -> HubResult<SearchPage<Passage>> {
        let wanted = q.vaults.clone();
        let search = Arc::clone(&self.search);
        self.guarded::<Search, _, _>(who, &wanted, move |permit| async move {
            search.run(permit, &q).await
        })
        .await
    }

    /// Reads source text for `at` under `who`'s grant.
    ///
    /// ID-addressed reads evaluate against [`VaultSelector::All`] so
    /// [`SourceReader`] resolves the target under the caller's effective scope
    /// and returns [`HubError::NotFound`] for out-of-scope IDs (preventing ID
    /// existence oracles).
    pub async fn read(
        &self,
        who: &Principal,
        at: SourceRef,
        cursor: Option<Cursor>,
    ) -> HubResult<ListPage<SourceText>> {
        let wanted = VaultSelector::all();
        let read = Arc::clone(&self.read);
        self.guarded::<Read, _, _>(who, &wanted, move |permit| async move {
            read.run(permit, &at, cursor.as_ref()).await
        })
        .await
    }

    /// Recalls remembered facts across `q.vaults` under `who`'s grant.
    pub async fn recall(&self, who: &Principal, q: RecallQuery) -> HubResult<ListPage<MemoryFact>> {
        let wanted = q.vaults.clone();
        let recall = Arc::clone(&self.recall);
        self.guarded::<Recall, _, _>(who, &wanted, move |permit| async move {
            recall.run(permit, &q).await
        })
        .await
    }

    /// Adopts a staged blob into the hub library under `who`'s grant.
    pub async fn import(&self, who: &Principal, req: ImportRequest) -> HubResult<ImportReceipt> {
        let wanted = req
            .meta
            .target_vault
            .clone()
            .map_or(ImportTarget::Unfiled, ImportTarget::Vault);
        let uplink = self.uplink.clone();
        self.guarded::<Import, _, _>(who, &wanted, move |permit| async move {
            let uplink = uplink.ok_or(HubError::FeatureDisabled)?;
            uplink.ingestor.run(permit, req).await
        })
        .await
    }

    /// Checks whether `sha256` is visible to `who` (either staged by `who` or
    /// already imported inside `who`'s writable vaults).
    pub async fn check_blob(
        &self,
        who: &Principal,
        sha256: ContentDigest,
    ) -> HubResult<BlobPresence> {
        let uplink = self.uplink.clone();
        self.guarded_with_timeout::<Stage, _, _>(
            who,
            &(),
            "blob_check",
            self.settings.request_timeout,
            move |permit| async move {
                let uplink = uplink.ok_or(HubError::FeatureDisabled)?;
                uplink.staging.check(permit, &sha256).await
            },
        )
        .await
    }

    /// Streams and verifies an uploaded blob into staging under `who`'s grant,
    /// bounded by [`HubSettings::upload_timeout`].
    pub async fn stage_blob(
        &self,
        who: &Principal,
        sha256: ContentDigest,
        stream: BlobStream,
    ) -> HubResult<StagedBlob> {
        let uplink = self.uplink.clone();
        self.guarded_with_timeout::<Stage, _, _>(
            who,
            &(),
            "blob_stage",
            self.settings.upload_timeout,
            move |permit| async move {
                let uplink = uplink.ok_or(HubError::FeatureDisabled)?;
                uplink.staging.stage(permit, &sha256, stream).await
            },
        )
        .await
    }

    /// Proposes a new memory fact (`remember`) under `who`'s grant.
    pub async fn propose(
        &self,
        who: &Principal,
        req: ProposeRequest,
    ) -> HubResult<ProposalReceipt> {
        let wanted = req.scope.clone();
        let wiring = self.memory_write.clone();
        self.guarded_with_timeout::<Propose, _, _>(
            who,
            &wanted,
            "remember",
            self.settings.request_timeout,
            move |permit| async move {
                let wiring = wiring.ok_or(HubError::FeatureDisabled)?;
                wiring.propose.run(permit, req).await
            },
        )
        .await
    }

    /// Queues a revision (`revise`) to an existing memory fact under `who`'s grant.
    pub async fn revise(&self, who: &Principal, req: ReviseRequest) -> HubResult<ProposalReceipt> {
        let wiring = self.memory_write.clone();
        self.guarded_with_timeout::<Revise, _, _>(
            who,
            &(),
            "revise",
            self.settings.request_timeout,
            move |permit| async move {
                let wiring = wiring.ok_or(HubError::FeatureDisabled)?;
                wiring.revise.run(permit, req).await
            },
        )
        .await
    }

    /// Atomically withdraws a pending proposal owned by `who`, or reports its
    /// already-decided state (and resulting `memory_id` when accepted) so a
    /// spoke can immediately follow up with `revise`.
    pub async fn withdraw_proposal(
        &self,
        who: &Principal,
        proposal_id: ProposalId,
    ) -> HubResult<WithdrawReceipt> {
        let wiring = self.memory_write.clone();
        self.guarded_with_timeout::<Withdraw, _, _>(
            who,
            &(),
            Withdraw::OPERATION_NAME,
            self.settings.request_timeout,
            move |permit| async move {
                let wiring = wiring.ok_or(HubError::FeatureDisabled)?;
                wiring.withdraw.run(permit, &proposal_id).await
            },
        )
        .await
    }

    /// Lists readable library documents for deterministic hub → local pull sync
    /// (requires [`crate::domain::Capability::Sync`]).
    pub async fn list_documents(
        &self,
        who: &Principal,
        query: ManifestQuery,
    ) -> HubResult<ListPage<ManifestEntry>> {
        let wanted = query.vaults.clone();
        let sync = self.sync.clone();
        self.guarded_with_timeout::<Sync, _, _>(
            who,
            &wanted,
            "list_documents",
            self.settings.request_timeout,
            move |permit| async move {
                let sync = sync.ok_or(HubError::FeatureDisabled)?;
                sync.manifest.run(permit, &query).await
            },
        )
        .await
    }

    /// Lists readable memory entries (including explicit `forgotten`/`resolved`/
    /// `superseded` status) for deterministic hub → local pull sync (requires
    /// [`crate::domain::Capability::Sync`]).
    pub async fn list_memory_sync(
        &self,
        who: &Principal,
        query: MemorySyncQuery,
    ) -> HubResult<MemorySyncPage> {
        let wanted = query.vaults.clone();
        let sync = self.sync.clone();
        self.guarded_with_timeout::<Sync, _, _>(
            who,
            &wanted,
            "list_memory_sync",
            self.settings.request_timeout,
            move |permit| async move {
                let sync = sync.ok_or(HubError::FeatureDisabled)?;
                sync.memory_feed.run(permit, &query).await
            },
        )
        .await
    }

    /// Opens a scoped streaming download for `sha256`, bounded by
    /// [`HubSettings::upload_timeout`] (requires [`crate::domain::Capability::Sync`]).
    pub async fn open_blob(
        &self,
        who: &Principal,
        sha256: ContentDigest,
    ) -> HubResult<BlobDownload> {
        let wanted = VaultSelector::all();
        let sync = self.sync.clone();
        self.guarded_with_timeout::<Sync, _, _>(
            who,
            &wanted,
            "blob_download",
            self.settings.upload_timeout,
            move |permit| async move {
                let sync = sync.ok_or(HubError::FeatureDisabled)?;
                sync.blobs.run(permit, &sha256).await
            },
        )
        .await
    }

    /// Single cross-cutting path using [`HubSettings::request_timeout`].
    async fn guarded<A, T, Fut>(
        &self,
        who: &Principal,
        wanted: &A::Target,
        run: impl FnOnce(Permit<A>) -> Fut,
    ) -> HubResult<T>
    where
        A: Action,
        T: Audited,
        Fut: Future<Output = HubResult<T>> + Send,
    {
        self.guarded_with_timeout(
            who,
            wanted,
            A::OPERATION_NAME,
            self.settings.request_timeout,
            run,
        )
        .await
    }

    /// Single cross-cutting path: permit → deadline → audit (with `Drop`
    /// guard attempting synchronous `try_record` on cancellation).
    async fn guarded_with_timeout<A, T, Fut>(
        &self,
        who: &Principal,
        wanted: &A::Target,
        operation: &'static str,
        timeout: Duration,
        run: impl FnOnce(Permit<A>) -> Fut,
    ) -> HubResult<T>
    where
        A: Action,
        T: Audited,
        Fut: Future<Output = HubResult<T>> + Send,
    {
        let started_at = Instant::now();
        let client_id = who.client().clone();

        let permit = match self.policy.permit::<A>(who, wanted) {
            Ok(permit) => permit,
            Err(denied) => {
                let entry = AuditEntry::new(
                    client_id,
                    operation,
                    AuditOutcome::from(&denied),
                    Vec::new(),
                    elapsed_ms(started_at),
                    self.clock.now(),
                );
                let mut guard =
                    CancelAuditGuard::disarmed(Arc::clone(&self.audit), Arc::clone(&self.clock));
                self.record_guarded(entry, &mut guard).await;
                return Err(HubError::Denied(denied));
            }
        };

        let mut cancel_guard = CancelAuditGuard::armed_cancel(
            Arc::clone(&self.audit),
            Arc::clone(&self.clock),
            client_id.clone(),
            operation,
            started_at,
        );

        let result = match tokio::time::timeout(timeout, run(permit)).await {
            Ok(res) => res,
            Err(_) => Err(HubError::TimedOut),
        };

        let (outcome, result_ids) = match &result {
            Ok(value) => (AuditOutcome::Ok, value.audited_ids()),
            Err(err) => (AuditOutcome::from(err), Vec::new()),
        };
        let entry = AuditEntry::new(
            client_id,
            operation,
            outcome,
            result_ids,
            elapsed_ms(started_at),
            self.clock.now(),
        );
        self.record_guarded(entry, &mut cancel_guard).await;

        result
    }

    /// Tries synchronous non-blocking audit enqueue first; if the sink cannot
    /// accept immediately, keeps `guard` armed with `PendingEntry` while
    /// awaiting [`AuditLog::record`] so cancellation during backpressure still
    /// attempts a synchronous `try_record` on drop.
    async fn record_guarded(&self, entry: AuditEntry, guard: &mut CancelAuditGuard) {
        match self.audit.try_record(entry) {
            Ok(()) => guard.disarm(),
            Err(entry) => {
                guard.set_pending_entry(entry.clone());
                self.audit.record(entry).await;
                guard.disarm();
            }
        }
    }
}

enum GuardState {
    PendingCancel {
        client_id: ClientId,
        operation: &'static str,
        started_at: Instant,
    },
    PendingEntry(AuditEntry),
    Disarmed,
}

struct CancelAuditGuard {
    audit: Arc<dyn AuditLog>,
    clock: Arc<dyn Clock>,
    state: GuardState,
}

impl CancelAuditGuard {
    fn armed_cancel(
        audit: Arc<dyn AuditLog>,
        clock: Arc<dyn Clock>,
        client_id: ClientId,
        operation: &'static str,
        started_at: Instant,
    ) -> Self {
        Self {
            audit,
            clock,
            state: GuardState::PendingCancel {
                client_id,
                operation,
                started_at,
            },
        }
    }

    fn disarmed(audit: Arc<dyn AuditLog>, clock: Arc<dyn Clock>) -> Self {
        Self {
            audit,
            clock,
            state: GuardState::Disarmed,
        }
    }

    fn set_pending_entry(&mut self, entry: AuditEntry) {
        self.state = GuardState::PendingEntry(entry);
    }

    fn disarm(&mut self) {
        self.state = GuardState::Disarmed;
    }
}

impl Drop for CancelAuditGuard {
    fn drop(&mut self) {
        let state = std::mem::replace(&mut self.state, GuardState::Disarmed);
        let entry = match state {
            GuardState::PendingCancel {
                client_id,
                operation,
                started_at,
            } => AuditEntry::new(
                client_id,
                operation,
                AuditOutcome::Cancelled,
                Vec::new(),
                elapsed_ms(started_at),
                self.clock.now(),
            ),
            GuardState::PendingEntry(entry) => entry,
            GuardState::Disarmed => return,
        };

        if let Err(dropped) = self.audit.try_record(entry) {
            tracing::warn!(
                client_id = %dropped.client_id,
                operation = %dropped.operation,
                outcome = ?dropped.outcome,
                "audit sink could not accept entry synchronously on drop; entry dropped"
            );
        }
    }
}

fn elapsed_ms(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}
