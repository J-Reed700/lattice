//! The [`Hub`] façade and its single cross-cutting execution guard.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::{
    AcceptanceRules, AuditEntry, AuditOutcome, Audited, BlobDownload, BlobPresence, ClientId,
    ContentDigest, Cursor, FactScope, HubError, HubResult, ImportReceipt, ImportRequest,
    InstanceId, ListPage, ManifestEntry, ManifestQuery, MemoryFact, Passage, PassageQuery,
    Principal, ProposalReceipt, ProposeRequest, RecallQuery, ReviseRequest, SearchPage, SourceRef,
    SourceText, StagedBlob, VaultSelector, DEFAULT_REQUEST_TIMEOUT, DEFAULT_UPLOAD_TIMEOUT,
};
use crate::policy::{Action, Import, Permit, Policy, Propose, Read, Recall, Revise, Search};
use crate::ports::{
    AuditLog, BlobReader, BlobStaging, BlobStream, DocumentManifest, Ingestor, MemoryRecall,
    MemoryWriter, PassageSearch, ProvenanceLookup, ReviewQueue, SourceReader,
};
use crate::use_cases::{
    DownloadBlob, ImportDocument, ListManifest, ProposeMemory, ReadSource, RecallMemory,
    ReviseMemory, SearchKnowledge, StageBlob,
};

/// Runtime settings for [`Hub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubSettings {
    /// Deadline applied to query/read/recall/import operations so stalled
    /// calls release worker tasks promptly.
    pub request_timeout: Duration,
    /// Deadline applied to streaming blob uploads (separate from
    /// `request_timeout` so large legitimate uploads are not aborted early).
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

struct MemoryQueueWiring {
    queue: Arc<dyn ReviewQueue>,
    provenance: Arc<dyn ProvenanceLookup>,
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
    recall_port: Arc<dyn MemoryRecall>,
    import: Option<Arc<ImportDocument>>,
    staging: Option<Arc<StageBlob>>,
    review_queue: Option<Arc<MemoryQueueWiring>>,
    memory_writer: Option<Arc<dyn MemoryWriter>>,
    document_manifest: Option<Arc<ListManifest>>,
    blob_reader: Option<Arc<DownloadBlob>>,
    hub_instance: InstanceId,
    audit: Arc<dyn AuditLog>,
    settings: HubSettings,
}

impl Hub {
    /// Constructs a read-only [`Hub`] from concrete read ports, audit sink, and settings.
    pub fn new(
        search: Arc<dyn PassageSearch>,
        reader: Arc<dyn SourceReader>,
        recall: Arc<dyn MemoryRecall>,
        audit: Arc<dyn AuditLog>,
        settings: HubSettings,
    ) -> Self {
        Self {
            policy: Policy::new(),
            search: Arc::new(SearchKnowledge::new(search)),
            read: Arc::new(ReadSource::new(reader)),
            recall: Arc::new(RecallMemory::new(Arc::clone(&recall))),
            recall_port: recall,
            import: None,
            staging: None,
            review_queue: None,
            memory_writer: None,
            document_manifest: None,
            blob_reader: None,
            hub_instance: default_hub_instance(),
            audit,
            settings,
        }
    }

    /// Constructs a read-only [`Hub`] with [`HubSettings::default`].
    pub fn with_defaults(
        search: Arc<dyn PassageSearch>,
        reader: Arc<dyn SourceReader>,
        recall: Arc<dyn MemoryRecall>,
        audit: Arc<dyn AuditLog>,
    ) -> Self {
        Self::new(search, reader, recall, audit, HubSettings::default())
    }

    /// Wires an [`Ingestor`] enabling [`Hub::import`].
    pub fn with_ingestor(mut self, ingestor: Arc<dyn Ingestor>) -> Self {
        self.import = Some(Arc::new(ImportDocument::new(ingestor)));
        self
    }

    /// Wires a [`BlobStaging`] backend enabling [`Hub::check_blob`] and [`Hub::stage_blob`].
    pub fn with_blob_staging(mut self, staging: Arc<dyn BlobStaging>) -> Self {
        self.staging = Some(Arc::new(StageBlob::new(staging)));
        self
    }

    /// Wires a [`ReviewQueue`] and [`ProvenanceLookup`], enabling
    /// [`Hub::propose`] and [`Hub::revise`] (queue-only unless
    /// [`Hub::with_memory_writer`] is also called).
    pub fn with_review_queue(
        mut self,
        queue: Arc<dyn ReviewQueue>,
        provenance: Arc<dyn ProvenanceLookup>,
    ) -> Self {
        self.review_queue = Some(Arc::new(MemoryQueueWiring { queue, provenance }));
        self
    }

    /// Wires an optional [`MemoryWriter`] allowing eligible space-scoped
    /// proposals to auto-apply when `auto_accept_pool_memory` is enabled.
    ///
    /// Order-independent with [`Hub::with_review_queue`].
    pub fn with_memory_writer(mut self, writer: Arc<dyn MemoryWriter>) -> Self {
        self.memory_writer = Some(writer);
        self
    }

    /// Sets the stable hub [`InstanceId`] stamped into provenance when a
    /// request does not specify `origin_instance`.
    ///
    /// Order-independent with [`Hub::with_review_queue`].
    pub fn with_instance_id(mut self, instance_id: InstanceId) -> Self {
        self.hub_instance = instance_id;
        self
    }

    /// Wires a [`DocumentManifest`] backend enabling [`Hub::list_documents`].
    ///
    /// Order-independent with [`Hub::with_blob_reader`].
    pub fn with_document_manifest(mut self, manifest: Arc<dyn DocumentManifest>) -> Self {
        self.document_manifest = Some(Arc::new(ListManifest::new(manifest)));
        self
    }

    /// Wires a [`BlobReader`] backend enabling [`Hub::open_blob`].
    ///
    /// Order-independent with [`Hub::with_document_manifest`].
    pub fn with_blob_reader(mut self, reader: Arc<dyn BlobReader>) -> Self {
        self.blob_reader = Some(Arc::new(DownloadBlob::new(reader)));
        self
    }

    /// Returns the hub's stable [`InstanceId`].
    pub fn instance_id(&self) -> &InstanceId {
        &self.hub_instance
    }

    /// Returns `true` if document import is configured on this hub.
    pub fn supports_import(&self) -> bool {
        self.import.is_some()
    }

    /// Returns `true` if staged blob upload/check routes are configured on this hub.
    pub fn supports_blob_staging(&self) -> bool {
        self.staging.is_some()
    }

    /// Returns `true` if memory proposals (`remember`) are configured on this hub.
    pub fn supports_remember(&self) -> bool {
        self.review_queue.is_some()
    }

    /// Returns `true` if memory revisions (`revise`) are configured on this hub.
    pub fn supports_revise(&self) -> bool {
        self.review_queue.is_some()
    }

    /// Returns `true` if both document manifest listing and blob downloads are
    /// configured on this hub.
    pub fn supports_pull_sync(&self) -> bool {
        self.document_manifest.is_some() && self.blob_reader.is_some()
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
            .map_or_else(VaultSelector::all, |vault| VaultSelector::only([vault]));
        let import = self.import.clone();
        self.guarded::<Import, _, _>(who, &wanted, move |permit| async move {
            let use_case = import.ok_or(HubError::FeatureDisabled)?;
            use_case.run(permit, req).await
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
        let wanted = VaultSelector::all();
        let staging = self.staging.clone();
        self.guarded_with_timeout::<Import, _, _>(
            who,
            &wanted,
            "blob_check",
            self.settings.request_timeout,
            move |permit| async move {
                let use_case = staging.ok_or(HubError::FeatureDisabled)?;
                use_case.check(permit, &sha256).await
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
        let wanted = VaultSelector::all();
        let staging = self.staging.clone();
        self.guarded_with_timeout::<Import, _, _>(
            who,
            &wanted,
            "blob_stage",
            self.settings.upload_timeout,
            move |permit| async move {
                let use_case = staging.ok_or(HubError::FeatureDisabled)?;
                use_case.stage(permit, &sha256, stream).await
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
        let wanted = match &req.scope {
            FactScope::Personal => VaultSelector::all(),
            FactScope::Space(vault_id) => VaultSelector::only([vault_id.clone()]),
        };
        let wiring = self.review_queue.clone();
        let writer = self.memory_writer.clone();
        let hub_instance = self.hub_instance.clone();
        self.guarded_with_timeout::<Propose, _, _>(
            who,
            &wanted,
            "remember",
            self.settings.request_timeout,
            move |permit| async move {
                let wiring = wiring.ok_or(HubError::FeatureDisabled)?;
                let use_case = ProposeMemory::new(
                    Arc::clone(&wiring.queue),
                    writer,
                    Arc::clone(&wiring.provenance),
                    AcceptanceRules::new(),
                    hub_instance,
                );
                use_case.run(permit, req).await
            },
        )
        .await
    }

    /// Queues a revision (`revise`) to an existing memory fact under `who`'s grant.
    pub async fn revise(&self, who: &Principal, req: ReviseRequest) -> HubResult<ProposalReceipt> {
        let wanted = VaultSelector::all();
        let wiring = self.review_queue.clone();
        let recall = Arc::clone(&self.recall_port);
        let hub_instance = self.hub_instance.clone();
        self.guarded_with_timeout::<Revise, _, _>(
            who,
            &wanted,
            "revise",
            self.settings.request_timeout,
            move |permit| async move {
                let wiring = wiring.ok_or(HubError::FeatureDisabled)?;
                let use_case = ReviseMemory::new(
                    recall,
                    Arc::clone(&wiring.queue),
                    Arc::clone(&wiring.provenance),
                    hub_instance,
                );
                use_case.run(permit, req).await
            },
        )
        .await
    }

    /// Lists readable library documents for deterministic hub → local pull sync.
    pub async fn list_documents(
        &self,
        who: &Principal,
        query: ManifestQuery,
    ) -> HubResult<ListPage<ManifestEntry>> {
        let wanted = query.vaults.clone();
        let manifest = self.document_manifest.clone();
        self.guarded_with_timeout::<Read, _, _>(
            who,
            &wanted,
            "list_documents",
            self.settings.request_timeout,
            move |permit| async move {
                let use_case = manifest.ok_or(HubError::FeatureDisabled)?;
                use_case.run(permit, &query).await
            },
        )
        .await
    }

    /// Opens a scoped streaming download for `sha256`, bounded by
    /// [`HubSettings::upload_timeout`].
    pub async fn open_blob(
        &self,
        who: &Principal,
        sha256: ContentDigest,
    ) -> HubResult<BlobDownload> {
        let wanted = VaultSelector::all();
        let reader = self.blob_reader.clone();
        self.guarded_with_timeout::<Read, _, _>(
            who,
            &wanted,
            "blob_download",
            self.settings.upload_timeout,
            move |permit| async move {
                let use_case = reader.ok_or(HubError::FeatureDisabled)?;
                use_case.run(permit, &sha256).await
            },
        )
        .await
    }

    /// Single cross-cutting path using [`HubSettings::request_timeout`].
    async fn guarded<A, T, Fut>(
        &self,
        who: &Principal,
        wanted: &VaultSelector,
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
        wanted: &VaultSelector,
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
                );
                let mut guard = CancelAuditGuard::disarmed(Arc::clone(&self.audit));
                self.record_guarded(entry, &mut guard).await;
                return Err(HubError::Denied(denied));
            }
        };

        let mut cancel_guard = CancelAuditGuard::armed_cancel(
            Arc::clone(&self.audit),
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
    state: GuardState,
}

impl CancelAuditGuard {
    fn armed_cancel(
        audit: Arc<dyn AuditLog>,
        client_id: ClientId,
        operation: &'static str,
        started_at: Instant,
    ) -> Self {
        Self {
            audit,
            state: GuardState::PendingCancel {
                client_id,
                operation,
                started_at,
            },
        }
    }

    fn disarmed(audit: Arc<dyn AuditLog>) -> Self {
        Self {
            audit,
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

fn default_hub_instance() -> InstanceId {
    InstanceId::new("hub").unwrap_or_else(|_| InstanceId::generate())
}
