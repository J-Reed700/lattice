#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use lattice_hub::domain::{
    AcceptedChange, AuditEntry, AuditOutcome, BlobPresence, Capability, CapabilitySet, ClientId,
    ContentDigest, Cursor, Degradation, Denied, DeniedReason, DocumentRef, EvidenceRef, FactKind,
    FactScope, Grant, GrantableSensitivity, HubError, HubResult, ImportFilename, ImportMeta,
    ImportReceipt, ImportRequest, InstanceId, ListPage, Locator, ManifestEntry, ManifestQuery,
    MemoryFact, MemoryId, MemorySyncEntry, MemorySyncPage, MemorySyncQuery, MemorySyncScopeSummary,
    MemorySyncStatus, OperationId, Passage, PassageId, PassageQuery, Principal, Proposal,
    ProposalDisposition, ProposalId, ProposalState, ProposeRequest, Provenance, QueueReason,
    QueueReceipt, RecallQuery, ReviseRequest, RevisionAction, SearchPage, SourceRef, SourceText,
    StagedBlob, Trust, Validity, VaultId, VaultSelector, VaultSummary, WithdrawReceipt,
    DEFAULT_UPLOAD_TIMEOUT,
};
use lattice_hub::policy::{EffectiveScope, WriteScope};
use lattice_hub::ports::{
    AuditLog, BlobDownload, BlobReader, BlobStaging, BlobStream, Clock, DocumentManifest,
    IdGenerator, Ingestor, MemoryRecall, MemorySyncFeed, MemoryWriter, PassageSearch,
    ProvenanceLookup, ReviewQueue, SourceReader,
};
use lattice_hub::{Hub, HubSettings, MemoryWritePorts, ReadPorts, SyncPorts, UplinkPorts};
use tokio::sync::Notify;

fn assert_send<F: Future + Send>(_: F) {}

fn sample_provenance() -> Provenance {
    Provenance {
        instance: InstanceId::new("hub-1").unwrap(),
        client: None,
        trust: Trust::Owner,
        observed_at: Utc::now(),
    }
}

fn sample_passage(id: &str, vault: &str) -> Passage {
    Passage {
        id: PassageId::new(id).unwrap(),
        document: DocumentRef {
            id: "doc-1".to_owned(),
            title: "Notes".to_owned(),
            path_or_url: Some("/notes.md".to_owned()),
        },
        locator: Locator {
            page: Some(1),
            section: Some("Intro".to_owned()),
            char_start: Some(0),
            char_end: Some(42),
        },
        text: "hello lattice".to_owned(),
        score: 0.95,
        vaults: vec![VaultId::new(vault).unwrap()],
        provenance: sample_provenance(),
    }
}

fn sample_source_text(id: &str, vault: &str) -> SourceText {
    SourceText {
        id: PassageId::new(id).unwrap(),
        document: DocumentRef {
            id: "doc-1".to_owned(),
            title: "Notes".to_owned(),
            path_or_url: None,
        },
        locator: Locator::default(),
        text: "full source text".to_owned(),
        vaults: vec![VaultId::new(vault).unwrap()],
        provenance: sample_provenance(),
    }
}

fn sample_fact(id: &str) -> MemoryFact {
    MemoryFact {
        id: MemoryId::new(id).unwrap(),
        statement: "User prefers Rust".to_owned(),
        kind: FactKind::Preference,
        scope: FactScope::Personal,
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: sample_provenance(),
    }
}

fn owner() -> Principal {
    Principal::from_authenticated(ClientId::new("owner").unwrap(), Grant::owner_default())
}

#[derive(Default)]
struct FakeAudit {
    entries: Mutex<Vec<AuditEntry>>,
    recorded: Notify,
}

impl FakeAudit {
    fn entries(&self) -> Vec<AuditEntry> {
        self.entries.lock().unwrap().clone()
    }
}

#[async_trait]
impl AuditLog for FakeAudit {
    async fn record(&self, entry: AuditEntry) {
        self.entries.lock().unwrap().push(entry);
        self.recorded.notify_one();
    }

    fn try_record(&self, entry: AuditEntry) -> Result<(), AuditEntry> {
        let Ok(mut entries) = self.entries.try_lock() else {
            return Err(entry);
        };
        entries.push(entry);
        self.recorded.notify_one();
        Ok(())
    }
}

/// Audit sink that declines `try_record` and blocks inside `record().await`,
/// verifying fallback delivery on cancel-during-audit without spawning tasks.
struct BackpressuredAudit {
    fallback_entries: Mutex<Vec<AuditEntry>>,
    entered_record: Notify,
    allow_fallback: std::sync::atomic::AtomicBool,
}

impl BackpressuredAudit {
    fn new() -> Self {
        Self {
            fallback_entries: Mutex::new(Vec::new()),
            entered_record: Notify::new(),
            allow_fallback: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn entries(&self) -> Vec<AuditEntry> {
        self.fallback_entries.lock().unwrap().clone()
    }
}

#[async_trait]
impl AuditLog for BackpressuredAudit {
    async fn record(&self, _entry: AuditEntry) {
        self.allow_fallback.store(true, Ordering::SeqCst);
        self.entered_record.notify_one();
        std::future::pending::<()>().await;
    }

    fn try_record(&self, entry: AuditEntry) -> Result<(), AuditEntry> {
        if !self.allow_fallback.load(Ordering::SeqCst) {
            return Err(entry);
        }
        let Ok(mut entries) = self.fallback_entries.try_lock() else {
            return Err(entry);
        };
        entries.push(entry);
        Ok(())
    }
}

struct FakeSearch {
    calls: AtomicUsize,
    mode: SearchMode,
}

enum SearchMode {
    Ok(SearchPage<Passage>),
    Delay(Duration),
    WaitForever(Arc<Notify>),
}

impl FakeSearch {
    fn with_mode(mode: SearchMode) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            mode,
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PassageSearch for FakeSearch {
    async fn search(
        &self,
        _q: &PassageQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match &self.mode {
            SearchMode::Ok(page) => Ok(page.clone()),
            SearchMode::Delay(duration) => {
                tokio::time::sleep(*duration).await;
                Ok(SearchPage::ok(Vec::new()))
            }
            SearchMode::WaitForever(entered) => {
                entered.notify_one();
                std::future::pending::<HubResult<SearchPage<Passage>>>().await
            }
        }
    }
}

struct FakeReader {
    result: HubResult<ListPage<SourceText>>,
}

#[async_trait]
impl SourceReader for FakeReader {
    async fn read(
        &self,
        _at: &SourceRef,
        _cursor: Option<&Cursor>,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<SourceText>> {
        self.result.clone()
    }
}

struct FakeRecall {
    result: HubResult<ListPage<MemoryFact>>,
}

#[async_trait]
impl MemoryRecall for FakeRecall {
    async fn recall(
        &self,
        _q: &RecallQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        self.result.clone()
    }

    async fn get_by_id(
        &self,
        id: &MemoryId,
        _scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>> {
        match &self.result {
            Ok(page) => Ok(page.items.iter().find(|f| &f.id == id).cloned()),
            Err(err) => Err(err.clone()),
        }
    }
}

fn test_instance_id() -> InstanceId {
    InstanceId::new("hub-test").unwrap()
}

fn build_hub(
    search: Arc<FakeSearch>,
    reader: Arc<FakeReader>,
    recall: Arc<FakeRecall>,
    audit: Arc<FakeAudit>,
    timeout: Duration,
) -> Hub {
    Hub::builder(
        test_instance_id(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit,
    )
    .settings(HubSettings {
        request_timeout: timeout,
        upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
    })
    .build()
}

#[tokio::test]
async fn hub_futures_are_send_and_search_records_audit_ids_and_degradation() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::degraded(
        vec![sample_passage("p-1", "v-1"), sample_passage("p-2", "v-1")],
        Degradation::EmbeddingsUnavailable,
    ))));
    let reader = Arc::new(FakeReader {
        result: Ok(ListPage::new(vec![sample_source_text("p-1", "v-1")], None)),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(
            vec![sample_fact("m-1")],
            Some(Cursor::new("cursor-2").unwrap()),
        )),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search.clone(),
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(5),
    );
    let who = owner();

    // Compile-time check that axum handlers can hold Hub futures across .await.
    assert_send(hub.search(&who, PassageQuery::new("rust", VaultSelector::all())));
    assert_send(hub.read(
        &who,
        SourceRef::Passage(PassageId::new("p-1").unwrap()),
        None,
    ));
    assert_send(hub.recall(&who, RecallQuery::new(VaultSelector::all())));

    let page = hub
        .search(&who, PassageQuery::new("rust", VaultSelector::all()))
        .await
        .unwrap();
    assert_eq!(page.degraded, Some(Degradation::EmbeddingsUnavailable));
    assert_eq!(page.items.len(), 2);
    assert_eq!(search.call_count(), 1);

    let entries = audit.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].operation, "search");
    assert_eq!(entries[0].client_id, ClientId::new("owner").unwrap());
    assert_eq!(entries[0].outcome, AuditOutcome::Ok);
    assert_eq!(entries[0].result_ids, vec!["p-1", "p-2"]);
}

#[tokio::test]
async fn hub_audits_capability_and_vault_denials_without_calling_ports() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search.clone(),
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(5),
    );

    let v_allowed = VaultId::new("allowed").unwrap();
    let v_secret = VaultId::new("secret").unwrap();

    let no_search = Principal::from_authenticated(
        ClientId::new("recall-only").unwrap(),
        Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .capabilities(CapabilitySet::single(Capability::Recall))
            .build()
            .unwrap(),
    );
    let err = hub
        .search(&no_search, PassageQuery::new("rust", VaultSelector::all()))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        HubError::Denied(Denied::MissingCapability(Capability::Search))
    );
    assert_eq!(search.call_count(), 0);

    let limited = Principal::from_authenticated(
        ClientId::new("limited").unwrap(),
        Grant::read_only(
            VaultSelector::only([v_allowed]),
            GrantableSensitivity::PERSONAL,
        ),
    );
    let err = hub
        .search(
            &limited,
            PassageQuery::new("rust", VaultSelector::only([v_secret.clone()])),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        HubError::Denied(Denied::ForbiddenVault(v_secret.clone()))
    );
    assert_eq!(search.call_count(), 0);

    let entries = audit.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].outcome,
        AuditOutcome::Denied(DeniedReason::MissingCapability {
            capability: Capability::Search
        })
    );
    assert_eq!(
        entries[1].outcome,
        AuditOutcome::Denied(DeniedReason::ForbiddenVault { vault: v_secret })
    );
}

#[tokio::test]
async fn hub_propagates_not_found_invalid_cursor_and_invalid_query() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Err(HubError::InvalidCursor),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search.clone(),
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(5),
    );
    let who = owner();

    assert_eq!(
        hub.read(
            &who,
            SourceRef::Document {
                id: "doc-outside-scope".to_owned(),
            },
            None,
        )
        .await
        .unwrap_err(),
        HubError::NotFound
    );

    assert_eq!(
        hub.read(
            &who,
            SourceRef::Document {
                id: "   ".to_owned(),
            },
            None,
        )
        .await
        .unwrap_err()
        .code()
        .as_str(),
        "invalid_query"
    );

    assert_eq!(
        hub.recall(&who, RecallQuery::new(VaultSelector::all()))
            .await
            .unwrap_err(),
        HubError::InvalidCursor
    );

    assert_eq!(search.call_count(), 0);

    let outcomes: Vec<AuditOutcome> = audit.entries().into_iter().map(|e| e.outcome).collect();
    assert_eq!(
        outcomes,
        vec![
            AuditOutcome::NotFound,
            AuditOutcome::InvalidQuery,
            AuditOutcome::InvalidCursor,
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn hub_audits_timeout_when_deadline_expires() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Delay(
        Duration::from_secs(10),
    )));
    let reader = Arc::new(FakeReader {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search,
        reader,
        recall,
        audit.clone(),
        Duration::from_millis(200),
    );

    let err = hub
        .search(&owner(), PassageQuery::new("slow", VaultSelector::all()))
        .await
        .unwrap_err();
    assert_eq!(err, HubError::TimedOut);

    let entries = audit.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, AuditOutcome::TimedOut);
    assert!(entries[0].result_ids.is_empty());
}

#[tokio::test]
async fn hub_audits_cancellation_via_drop_guard() {
    let entered = Arc::new(Notify::new());
    let search = Arc::new(FakeSearch::with_mode(SearchMode::WaitForever(
        entered.clone(),
    )));
    let reader = Arc::new(FakeReader {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search,
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(30),
    );

    let handle = tokio::spawn(async move {
        hub.search(&owner(), PassageQuery::new("hang", VaultSelector::all()))
            .await
    });

    // Wait until the request is actively inside the search port (past policy).
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("search port should be entered");

    // Cancel the in-flight request by aborting the task.
    handle.abort();
    let _ = handle.await;

    // Wait for the spawned cancellation audit write to finish.
    tokio::time::timeout(Duration::from_secs(2), audit.recorded.notified())
        .await
        .expect("cancellation audit entry should be recorded");

    let entries = audit.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].operation, "search");
    assert_eq!(entries[0].outcome, AuditOutcome::Cancelled);
    assert!(entries[0].result_ids.is_empty());
}

#[tokio::test]
async fn hub_preserves_completed_and_denied_audit_entries_if_cancelled_during_record() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(vec![
        sample_passage("p-42", "v-1"),
    ]))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(BackpressuredAudit::new());
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_secs(5),
        upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
    })
    .build();

    // Completed Ok request suspended inside audit.record().await: cancelling
    // must still flush PendingEntry (not drop it or rewrite it as Cancelled).
    let hub_ok = hub.clone();
    let handle = tokio::spawn(async move {
        hub_ok
            .search(&owner(), PassageQuery::new("rust", VaultSelector::all()))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), audit.entered_record.notified())
        .await
        .expect("audit.record should be entered");
    handle.abort();
    let _ = handle.await;

    let entries = audit.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].outcome, AuditOutcome::Ok);
    assert_eq!(entries[0].result_ids, vec!["p-42"]);

    // Denied request suspended inside audit.record().await also flushes on drop.
    audit.allow_fallback.store(false, Ordering::SeqCst);
    let no_search = Principal::from_authenticated(
        ClientId::new("denied-client").unwrap(),
        Grant::builder().build().unwrap(),
    );
    let handle = tokio::spawn(async move {
        hub.search(&no_search, PassageQuery::new("rust", VaultSelector::all()))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), audit.entered_record.notified())
        .await
        .expect("denied audit.record should be entered");
    handle.abort();
    let _ = handle.await;

    let entries = audit.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[1].outcome,
        AuditOutcome::Denied(DeniedReason::MissingCapability {
            capability: Capability::Search
        })
    );
}

struct FakeBlobStaging {
    presence: HubResult<BlobPresence>,
    stage_result: HubResult<StagedBlob>,
    stage_delay: Option<Duration>,
    calls: AtomicUsize,
}

#[async_trait]
impl BlobStaging for FakeBlobStaging {
    async fn exists_for_scope(
        &self,
        _sha256: &ContentDigest,
        _client: &ClientId,
        _scope: &WriteScope,
    ) -> HubResult<BlobPresence> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.presence.clone()
    }

    async fn stage(
        &self,
        _sha256: &ContentDigest,
        _client: &ClientId,
        mut stream: BlobStream,
    ) -> HubResult<StagedBlob> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(delay) = self.stage_delay {
            tokio::time::sleep(delay).await;
        }
        let mut sink = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut sink)
            .await
            .unwrap();
        self.stage_result.clone()
    }
}

struct FakeIngestor {
    result: HubResult<ImportReceipt>,
    calls: AtomicUsize,
}

#[async_trait]
impl Ingestor for FakeIngestor {
    async fn import(
        &self,
        _client: &ClientId,
        _scope: &WriteScope,
        _req: ImportRequest,
    ) -> HubResult<ImportReceipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.clone()
    }
}

fn sample_digest() -> ContentDigest {
    ContentDigest::from_bytes([0x11u8; ContentDigest::LEN])
}

fn sample_import_req(vault: Option<VaultId>) -> ImportRequest {
    let mut meta = ImportMeta::new(ImportFilename::new("paper.pdf").unwrap());
    if let Some(v) = vault {
        meta = meta.with_target_vault(v);
    }
    ImportRequest {
        blob: sample_digest(),
        meta,
    }
}

fn spoke(vaults: VaultSelector) -> Principal {
    Principal::from_authenticated(
        ClientId::new("mac-spoke").unwrap(),
        Grant::spoke_write_only(vaults),
    )
}

#[tokio::test]
async fn hub_read_only_returns_feature_disabled_for_import_and_staging() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search,
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(5),
    );

    assert!(!hub.supports_import());
    assert!(!hub.supports_blob_staging());

    let caller = spoke(VaultSelector::all());
    assert_eq!(
        hub.import(&caller, sample_import_req(None))
            .await
            .unwrap_err(),
        HubError::FeatureDisabled
    );
    assert_eq!(
        hub.check_blob(&caller, sample_digest()).await.unwrap_err(),
        HubError::FeatureDisabled
    );
    let stream: BlobStream = Box::new(std::io::Cursor::new(b"hello".to_vec()));
    assert_eq!(
        hub.stage_blob(&caller, sample_digest(), stream)
            .await
            .unwrap_err(),
        HubError::FeatureDisabled
    );

    let ops: Vec<(String, AuditOutcome)> = audit
        .entries()
        .into_iter()
        .map(|e| (e.operation, e.outcome))
        .collect();
    assert_eq!(
        ops,
        vec![
            ("import".to_owned(), AuditOutcome::FeatureDisabled),
            ("blob_check".to_owned(), AuditOutcome::FeatureDisabled),
            ("blob_stage".to_owned(), AuditOutcome::FeatureDisabled),
        ]
    );
}

#[tokio::test]
async fn hub_import_check_and_stage_enforce_policy_audit_and_send() {
    let digest = sample_digest();
    let v_ok = VaultId::new("allowed").unwrap();
    let v_bad = VaultId::new("denied").unwrap();

    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let staging = Arc::new(FakeBlobStaging {
        presence: Ok(BlobPresence::Present { size_bytes: 5 }),
        stage_result: Ok(StagedBlob {
            sha256: digest,
            size_bytes: 5,
            already_staged: false,
        }),
        stage_delay: None,
        calls: AtomicUsize::new(0),
    });
    let ingestor = Arc::new(FakeIngestor {
        result: Ok(ImportReceipt {
            document: DocumentRef {
                id: "doc-99".to_owned(),
                title: "Paper".to_owned(),
                path_or_url: None,
            },
            vault: Some(v_ok.clone()),
            already_existed: false,
            indexing_queued: true,
        }),
        calls: AtomicUsize::new(0),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_secs(5),
        upload_timeout: Duration::from_secs(60),
    })
    .with_uplink(UplinkPorts {
        staging: staging.clone(),
        ingestor: ingestor.clone(),
    })
    .build();

    assert!(hub.supports_import());
    assert!(hub.supports_blob_staging());

    let caller = spoke(VaultSelector::only([v_ok.clone()]));
    assert_send(hub.import(&caller, sample_import_req(Some(v_ok.clone()))));
    assert_send(hub.check_blob(&caller, digest));
    assert_send(hub.stage_blob(
        &caller,
        digest,
        Box::new(std::io::Cursor::new(Vec::<u8>::new())),
    ));

    // Forbidden target vault fails loudly before calling ingestor.
    assert_eq!(
        hub.import(&caller, sample_import_req(Some(v_bad.clone())))
            .await
            .unwrap_err(),
        HubError::Denied(Denied::ForbiddenVault(v_bad))
    );
    assert_eq!(ingestor.calls.load(Ordering::SeqCst), 0);

    // Allowed check, stage, and import succeed and audit IDs cleanly.
    assert_eq!(
        hub.check_blob(&caller, digest).await.unwrap(),
        BlobPresence::Present { size_bytes: 5 }
    );
    let staged = hub
        .stage_blob(
            &caller,
            digest,
            Box::new(std::io::Cursor::new(b"hello".to_vec())),
        )
        .await
        .unwrap();
    assert_eq!(staged.size_bytes, 5);
    let receipt = hub
        .import(&caller, sample_import_req(Some(v_ok)))
        .await
        .unwrap();
    assert_eq!(receipt.document.id, "doc-99");
    assert_eq!(ingestor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(staging.calls.load(Ordering::SeqCst), 2);

    let entries = audit.entries();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[1].operation, "blob_check");
    assert!(entries[1].result_ids.is_empty());
    assert_eq!(entries[2].operation, "blob_stage");
    assert_eq!(entries[2].result_ids, vec![digest.to_hex()]);
    assert_eq!(entries[3].operation, "import");
    assert_eq!(entries[3].result_ids, vec!["doc-99"]);
}

#[tokio::test(start_paused = true)]
async fn hub_stage_blob_uses_upload_timeout_not_request_timeout() {
    let digest = sample_digest();
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let staging = Arc::new(FakeBlobStaging {
        presence: Ok(BlobPresence::Missing),
        stage_result: Ok(StagedBlob {
            sha256: digest,
            size_bytes: 3,
            already_staged: false,
        }),
        // Longer than request_timeout (200ms), shorter than upload_timeout (5s).
        stage_delay: Some(Duration::from_secs(2)),
        calls: AtomicUsize::new(0),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_millis(200),
        upload_timeout: Duration::from_secs(5),
    })
    .with_uplink(UplinkPorts {
        staging,
        ingestor: Arc::new(FakeIngestor {
            result: Err(HubError::BlobNotFound),
            calls: AtomicUsize::new(0),
        }),
    })
    .build();

    let caller = spoke(VaultSelector::all());
    let staged = hub
        .stage_blob(
            &caller,
            digest,
            Box::new(std::io::Cursor::new(b"abc".to_vec())),
        )
        .await
        .unwrap();
    assert_eq!(staged.size_bytes, 3);
    assert_eq!(audit.entries()[0].outcome, AuditOutcome::Ok);
}

struct FakeReviewQueue {
    proposals: Mutex<Vec<Proposal>>,
    by_op: Mutex<std::collections::HashMap<(ClientId, OperationId), ProposalId>>,
}

impl FakeReviewQueue {
    fn new() -> Self {
        Self {
            proposals: Mutex::new(Vec::new()),
            by_op: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn proposals(&self) -> Vec<Proposal> {
        self.proposals.lock().unwrap().clone()
    }
}

#[async_trait]
impl ReviewQueue for FakeReviewQueue {
    async fn enqueue(&self, proposal: Proposal) -> HubResult<QueueReceipt> {
        let key = (proposal.client_id.clone(), proposal.operation_id.clone());
        let mut by_op = self.by_op.lock().unwrap();
        if let Some(existing_id) = by_op.get(&key) {
            return Ok(QueueReceipt {
                proposal_id: existing_id.clone(),
                state: ProposalState::Pending,
                already_existed: true,
            });
        }
        let id = proposal.id.clone();
        by_op.insert(key, id.clone());
        self.proposals.lock().unwrap().push(proposal);
        Ok(QueueReceipt {
            proposal_id: id,
            state: ProposalState::Pending,
            already_existed: false,
        })
    }

    async fn withdraw(
        &self,
        client: &ClientId,
        proposal_id: &ProposalId,
    ) -> HubResult<WithdrawReceipt> {
        let mut guard = self.proposals.lock().unwrap();
        let Some(entry) = guard
            .iter_mut()
            .find(|p| &p.id == proposal_id && &p.client_id == client)
        else {
            return Err(HubError::NotFound);
        };
        let withdrawn = entry.state == ProposalState::Pending;
        if withdrawn {
            entry.state = ProposalState::Rejected;
        }
        Ok(WithdrawReceipt {
            proposal_id: entry.id.clone(),
            state: entry.state,
            withdrawn,
            memory_id: None,
        })
    }
}

struct FakeProvenance {
    trust: Trust,
    calls: AtomicUsize,
}

#[async_trait]
impl ProvenanceLookup for FakeProvenance {
    async fn trust_of(
        &self,
        _evidence: &[EvidenceRef],
        _scope: &EffectiveScope,
    ) -> HubResult<Trust> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.trust)
    }
}

struct FakeMemoryWriter {
    applied: Mutex<Vec<AcceptedChange>>,
}

#[async_trait]
impl MemoryWriter for FakeMemoryWriter {
    async fn apply(&self, change: AcceptedChange) -> HubResult<MemoryFact> {
        self.applied.lock().unwrap().push(change.clone());
        Ok(MemoryFact {
            id: MemoryId::new("applied-1").unwrap(),
            statement: change.statement,
            kind: change.kind,
            scope: change.scope,
            validity: change.validity,
            evidence: change.evidence,
            provenance: change.provenance,
        })
    }
}

struct ScopedMemoryStore {
    facts: Vec<(MemoryFact, lattice_hub::domain::Sensitivity)>,
}

#[async_trait]
impl MemoryRecall for ScopedMemoryStore {
    async fn recall(
        &self,
        _q: &RecallQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        Ok(ListPage::new(Vec::new(), None))
    }

    async fn get_by_id(
        &self,
        id: &MemoryId,
        scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>> {
        Ok(self
            .facts
            .iter()
            .find(|(fact, sens)| {
                if &fact.id != id {
                    return false;
                }
                match &fact.scope {
                    FactScope::Personal => scope.allows_personal_memory(Some(*sens)),
                    FactScope::Space(v) => scope.allows_space_memory(v, *sens),
                }
            })
            .map(|(fact, _)| fact.clone()))
    }
}

fn sample_evidence() -> EvidenceRef {
    EvidenceRef {
        document_id: "doc-1".to_owned(),
        passage_id: None,
        quote: None,
    }
}

#[tokio::test]
async fn hub_read_only_returns_feature_disabled_for_remember_and_revise() {
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let audit = Arc::new(FakeAudit::default());
    let hub = build_hub(
        search,
        reader,
        recall,
        audit.clone(),
        Duration::from_secs(5),
    );

    assert!(!hub.supports_remember());
    assert!(!hub.supports_revise());

    let who = owner();
    let prop_req = ProposeRequest::new(
        OperationId::new("op-1").unwrap(),
        "A fact",
        FactKind::Decision,
        FactScope::Personal,
        Validity::default(),
        Vec::new(),
    )
    .unwrap();
    let rev_req = ReviseRequest::new(
        OperationId::new("op-2").unwrap(),
        MemoryId::new("m-1").unwrap(),
        RevisionAction::Forget,
        None,
        Vec::new(),
    )
    .unwrap();

    assert_eq!(
        hub.propose(&who, prop_req).await.unwrap_err(),
        HubError::FeatureDisabled
    );
    assert_eq!(
        hub.revise(&who, rev_req).await.unwrap_err(),
        HubError::FeatureDisabled
    );
}

struct FixedClock(chrono::DateTime<Utc>);

impl Clock for FixedClock {
    fn now(&self) -> chrono::DateTime<Utc> {
        self.0
    }
}

struct FixedIdGen {
    seq: AtomicUsize,
}

impl FixedIdGen {
    fn new() -> Self {
        Self {
            seq: AtomicUsize::new(1),
        }
    }
}

impl IdGenerator for FixedIdGen {
    fn next_proposal_id(&self) -> ProposalId {
        let n = self.seq.fetch_add(1, Ordering::SeqCst);
        ProposalId::new(format!("prop-{n}")).unwrap()
    }

    fn next_instance_id(&self) -> InstanceId {
        let n = self.seq.fetch_add(1, Ordering::SeqCst);
        InstanceId::new(format!("inst-{n}")).unwrap()
    }

    fn next_client_id(&self) -> ClientId {
        let n = self.seq.fetch_add(1, Ordering::SeqCst);
        ClientId::new(format!("client-{n}")).unwrap()
    }
}

#[tokio::test]
async fn hub_propose_enforces_scope_trust_idempotency_and_auto_apply() {
    let v_ok = VaultId::new("space-ok").unwrap();
    let v_bad = VaultId::new("space-bad").unwrap();
    let search = Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
        Vec::new(),
    ))));
    let reader = Arc::new(FakeReader {
        result: Err(HubError::NotFound),
    });
    let recall = Arc::new(FakeRecall {
        result: Ok(ListPage::new(Vec::new(), None)),
    });
    let queue = Arc::new(FakeReviewQueue::new());
    let provenance = Arc::new(FakeProvenance {
        trust: Trust::Owner,
        calls: AtomicUsize::new(0),
    });
    let writer = Arc::new(FakeMemoryWriter {
        applied: Mutex::new(Vec::new()),
    });
    let audit = Arc::new(FakeAudit::default());
    let fixed_now = chrono::DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);

    let hub = Hub::builder(
        InstanceId::new("hub-prod").unwrap(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_secs(5),
        upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
    })
    .clock(Arc::new(FixedClock(fixed_now)))
    .id_generator(Arc::new(FixedIdGen::new()))
    .with_memory_writes(MemoryWritePorts {
        queue: queue.clone(),
        provenance: provenance.clone(),
        writer: Some(writer.clone()),
    })
    .build();

    assert!(hub.supports_remember());
    assert!(hub.supports_revise());

    // 1. Space-restricted spoke cannot propose Personal scope.
    let spoke_scoped = spoke(VaultSelector::only([v_ok.clone()]));
    let personal_req = ProposeRequest::new(
        OperationId::new("op-pers").unwrap(),
        "Global personal fact",
        FactKind::EstablishedFact,
        FactScope::Personal,
        Validity::default(),
        vec![sample_evidence()],
    )
    .unwrap();
    assert_eq!(
        hub.propose(&spoke_scoped, personal_req).await.unwrap_err(),
        HubError::Denied(Denied::NoWriteAccess)
    );

    // 2. Space-restricted spoke cannot propose into forbidden vault.
    let bad_space_req = ProposeRequest::new(
        OperationId::new("op-bad").unwrap(),
        "Wrong space fact",
        FactKind::Decision,
        FactScope::Space(v_bad.clone()),
        Validity::default(),
        vec![sample_evidence()],
    )
    .unwrap();
    assert_eq!(
        hub.propose(&spoke_scoped, bad_space_req).await.unwrap_err(),
        HubError::Denied(Denied::ForbiddenVault(v_bad))
    );

    // 3. Write-only spoke proposing into granted space fails closed on provenance and queues.
    let spoke_ok_req = ProposeRequest::new(
        OperationId::new("op-spoke-1").unwrap(),
        "Spoke decision",
        FactKind::Decision,
        FactScope::Space(v_ok.clone()),
        Validity::default(),
        vec![sample_evidence()],
    )
    .unwrap();
    let receipt = hub
        .propose(&spoke_scoped, spoke_ok_req.clone())
        .await
        .unwrap();
    assert_eq!(receipt.queue_reason, Some(QueueReason::UntrustedEvidence));
    assert_eq!(provenance.calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        receipt.disposition,
        ProposalDisposition::Queued {
            already_existed: false,
            ..
        }
    ));

    // 4. Retrying with identical (client_id, operation_id) returns already_existed: true.
    let retry = hub.propose(&spoke_scoped, spoke_ok_req).await.unwrap();
    assert!(matches!(
        retry.disposition,
        ProposalDisposition::Queued {
            already_existed: true,
            ..
        }
    ));
    let proposals = queue.proposals();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].id.as_str(), "prop-1");
    assert_eq!(proposals[0].provenance.instance.as_str(), "hub-prod");
    assert_eq!(proposals[0].provenance.observed_at, fixed_now);
    assert_eq!(proposals[0].created_at, fixed_now);
    assert_eq!(audit.entries()[0].at, fixed_now);

    // 5. Auto-accept agent with read scope + trusted evidence auto-applies to space ledger.
    let auto_agent = Principal::from_authenticated(
        ClientId::new("trusted-agent").unwrap(),
        Grant::builder()
            .read_vaults(VaultSelector::only([v_ok.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([v_ok.clone()]))
            .capabilities(CapabilitySet::single(Capability::Propose))
            .auto_accept_pool_memory(true)
            .build()
            .unwrap(),
    );
    let auto_req = ProposeRequest::new(
        OperationId::new("op-auto-1").unwrap(),
        "Auto-accepted decision",
        FactKind::Decision,
        FactScope::Space(v_ok),
        Validity::default(),
        vec![sample_evidence()],
    )
    .unwrap();
    assert_send(hub.propose(&auto_agent, auto_req.clone()));
    let applied = hub.propose(&auto_agent, auto_req).await.unwrap();
    assert_eq!(applied.queue_reason, None);
    assert!(matches!(
        applied.disposition,
        ProposalDisposition::Applied { .. }
    ));
    assert_eq!(provenance.calls.load(Ordering::SeqCst), 1);
    let applied_changes = writer.applied.lock().unwrap();
    assert_eq!(applied_changes.len(), 1);
    assert_eq!(
        applied_changes[0].operation_id,
        OperationId::new("op-auto-1").unwrap()
    );
}

#[tokio::test]
async fn hub_revise_prevents_id_oracles_and_always_queues() {
    let v_ok = VaultId::new("space-ok").unwrap();
    let v_secret = VaultId::new("space-secret").unwrap();
    let visible_fact = MemoryFact {
        id: MemoryId::new("m-visible").unwrap(),
        statement: "Old statement".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(v_ok.clone()),
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: sample_provenance(),
    };
    let secret_fact = MemoryFact {
        id: MemoryId::new("m-secret").unwrap(),
        statement: "Restricted statement".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(v_secret),
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: sample_provenance(),
    };
    let recall = Arc::new(ScopedMemoryStore {
        facts: vec![
            (visible_fact, lattice_hub::domain::Sensitivity::Personal),
            (secret_fact, lattice_hub::domain::Sensitivity::Restricted),
        ],
    });
    let queue = Arc::new(FakeReviewQueue::new());
    let provenance = Arc::new(FakeProvenance {
        trust: Trust::Owner,
        calls: AtomicUsize::new(0),
    });
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Err(HubError::NotFound),
            }),
            recall,
        },
        Arc::new(FakeAudit::default()),
    )
    .with_memory_writes(MemoryWritePorts {
        queue: queue.clone(),
        provenance,
        writer: None,
    })
    .build();

    let agent = Principal::from_authenticated(
        ClientId::new("revise-agent").unwrap(),
        Grant::builder()
            .read_vaults(VaultSelector::only([v_ok.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([v_ok]))
            .capabilities(CapabilitySet::single(Capability::Revise).with(Capability::Recall))
            .auto_accept_pool_memory(true)
            .build()
            .unwrap(),
    );

    // Out-of-scope secret ID returns NotFound and never calls ReviewQueue.
    let secret_req = ReviseRequest::new(
        OperationId::new("rev-secret").unwrap(),
        MemoryId::new("m-secret").unwrap(),
        RevisionAction::Forget,
        None,
        Vec::new(),
    )
    .unwrap();
    assert_eq!(
        hub.revise(&agent, secret_req).await.unwrap_err(),
        HubError::NotFound
    );
    assert!(queue.proposals().is_empty());

    // In-scope visible ID always queues even with auto_accept_pool_memory = true.
    let visible_req = ReviseRequest::new(
        OperationId::new("rev-visible").unwrap(),
        MemoryId::new("m-visible").unwrap(),
        RevisionAction::correct("New statement").unwrap(),
        Some("Updated after review".to_owned()),
        vec![sample_evidence()],
    )
    .unwrap();
    assert_send(hub.revise(&agent, visible_req.clone()));
    let receipt = hub.revise(&agent, visible_req).await.unwrap();
    assert_eq!(
        receipt.queue_reason,
        Some(QueueReason::RevisionRequiresReview)
    );
    assert_eq!(queue.proposals().len(), 1);
}

struct FakeManifest {
    result: HubResult<ListPage<ManifestEntry>>,
    calls: AtomicUsize,
}

#[async_trait]
impl DocumentManifest for FakeManifest {
    async fn list_documents(
        &self,
        _query: &ManifestQuery,
        _scope: &EffectiveScope,
    ) -> HubResult<ListPage<ManifestEntry>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.clone()
    }
}

struct FakeBlobReader {
    bytes: Option<Vec<u8>>,
    delay: Option<Duration>,
    calls: AtomicUsize,
}

#[async_trait]
impl BlobReader for FakeBlobReader {
    async fn open_blob(
        &self,
        sha256: &ContentDigest,
        _scope: &EffectiveScope,
    ) -> HubResult<BlobDownload> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(delay) = self.delay {
            tokio::time::sleep(delay).await;
        }
        let Some(ref bytes) = self.bytes else {
            return Err(HubError::NotFound);
        };
        Ok(BlobDownload {
            sha256: *sha256,
            size_bytes: u64::try_from(bytes.len()).unwrap(),
            mime_type: Some("application/pdf".to_owned()),
            stream: Box::new(std::io::Cursor::new(bytes.clone())),
        })
    }
}

fn sample_manifest_entry(vault: VaultId) -> ManifestEntry {
    let now = Utc::now();
    ManifestEntry {
        document_id: "doc-sync-1".to_owned(),
        sha256: sample_digest(),
        filename: ImportFilename::new("paper.pdf").unwrap(),
        title: "Paper".to_owned(),
        mime_type: Some("application/pdf".to_owned()),
        source_url: None,
        size_bytes: 5,
        vaults: vec![VaultSummary {
            id: vault,
            name: "Research".to_owned(),
            sensitivity: GrantableSensitivity::PERSONAL,
        }],
        provenance: sample_provenance(),
        created_at: now,
        updated_at: now,
    }
}

struct FakeMemorySyncFeed {
    result: HubResult<MemorySyncPage>,
    last_caller: Mutex<Option<ClientId>>,
    calls: AtomicUsize,
}

impl FakeMemorySyncFeed {
    fn new(result: HubResult<MemorySyncPage>) -> Self {
        Self {
            result,
            last_caller: Mutex::new(None),
            calls: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl MemorySyncFeed for FakeMemorySyncFeed {
    async fn list_memory_sync(
        &self,
        _q: &MemorySyncQuery,
        _scope: &EffectiveScope,
        caller: &ClientId,
    ) -> HubResult<MemorySyncPage> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_caller.lock().unwrap() = Some(caller.clone());
        self.result.clone()
    }
}

#[tokio::test]
async fn hub_pull_sync_enforces_sync_capability_feature_flag_and_audits() {
    let digest = sample_digest();
    let v_ok = VaultId::new("v-ok").unwrap();
    let v_forbidden = VaultId::new("v-bad").unwrap();
    let audit = Arc::new(FakeAudit::default());

    let read_only_hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Err(HubError::NotFound),
            }),
            recall: Arc::new(FakeRecall {
                result: Ok(ListPage::new(Vec::new(), None)),
            }),
        },
        audit.clone(),
    )
    .build();
    let sync_caller = Principal::from_authenticated(
        ClientId::new("sync-spoke").unwrap(),
        Grant::spoke_sync(
            VaultSelector::only([v_ok.clone()]),
            GrantableSensitivity::PERSONAL,
            VaultSelector::only([v_ok.clone()]),
        ),
    );
    assert!(!read_only_hub.supports_pull_sync());
    assert_eq!(
        read_only_hub
            .list_documents(&sync_caller, ManifestQuery::new(VaultSelector::all()))
            .await
            .unwrap_err(),
        HubError::FeatureDisabled
    );
    assert_eq!(
        read_only_hub
            .list_memory_sync(&sync_caller, MemorySyncQuery::new(VaultSelector::all()))
            .await
            .unwrap_err(),
        HubError::FeatureDisabled
    );
    assert_eq!(
        read_only_hub
            .open_blob(&sync_caller, digest)
            .await
            .unwrap_err(),
        HubError::FeatureDisabled
    );

    let now = Utc::now();
    let manifest = Arc::new(FakeManifest {
        result: Ok(ListPage::new(
            vec![sample_manifest_entry(v_ok.clone())],
            Some(Cursor::new("next-1").unwrap()),
        )),
        calls: AtomicUsize::new(0),
    });
    let memory_feed = Arc::new(FakeMemorySyncFeed::new(Ok(MemorySyncPage {
        items: vec![MemorySyncEntry {
            id: MemoryId::new("m-sync-1").unwrap(),
            statement: "Forgotten fact".to_owned(),
            kind: FactKind::Decision,
            scope: FactScope::Space(v_ok.clone()),
            status: MemorySyncStatus::Forgotten,
            validity: Validity::default(),
            origin_operation_id: Some(OperationId::new("op-orig-1").unwrap()),
            created_at: now,
            updated_at: now,
        }],
        next_cursor: None,
        watermark: Some(Cursor::new("wm-1").unwrap()),
        omitted: 0,
        scope_summary: MemorySyncScopeSummary {
            include_personal_memory: false,
            accessible_vaults: vec![v_ok.clone()],
        },
    })));
    let blob_reader = Arc::new(FakeBlobReader {
        bytes: Some(b"hello".to_vec()),
        delay: None,
        calls: AtomicUsize::new(0),
    });
    let audit2 = Arc::new(FakeAudit::default());
    let hub = Hub::builder(
        InstanceId::new("hub-sync").unwrap(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Err(HubError::NotFound),
            }),
            recall: Arc::new(FakeRecall {
                result: Ok(ListPage::new(Vec::new(), None)),
            }),
        },
        audit2.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_secs(5),
        upload_timeout: Duration::from_secs(60),
    })
    .with_sync(SyncPorts {
        manifest: manifest.clone(),
        memory_feed: memory_feed.clone(),
        blobs: blob_reader.clone(),
    })
    .build();

    assert!(hub.supports_pull_sync());
    assert_eq!(hub.instance_id().as_str(), "hub-sync");

    // Plain Read/Owner grant (without Capability::Sync) is denied all sync routes.
    let reader_only = owner();
    assert_eq!(
        hub.list_documents(&reader_only, ManifestQuery::new(VaultSelector::all()))
            .await
            .unwrap_err(),
        HubError::Denied(Denied::MissingCapability(Capability::Sync))
    );
    assert_eq!(
        hub.list_memory_sync(&reader_only, MemorySyncQuery::new(VaultSelector::all()))
            .await
            .unwrap_err(),
        HubError::Denied(Denied::MissingCapability(Capability::Sync))
    );
    assert_eq!(
        hub.open_blob(&reader_only, digest).await.unwrap_err(),
        HubError::Denied(Denied::MissingCapability(Capability::Sync))
    );

    // Sync capability with read_ceiling: None is denied NoReadAccess.
    let sync_no_ceiling = Principal::from_authenticated(
        ClientId::new("no-ceiling-sync").unwrap(),
        Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(None)
            .capabilities(CapabilitySet::single(Capability::Sync))
            .build()
            .unwrap(),
    );
    assert_eq!(
        hub.open_blob(&sync_no_ceiling, digest).await.unwrap_err(),
        HubError::Denied(Denied::NoReadAccess)
    );

    // Scoped sync spoke requesting forbidden vault fails loudly.
    assert_eq!(
        hub.list_documents(
            &sync_caller,
            ManifestQuery::new(VaultSelector::only([v_forbidden.clone()])),
        )
        .await
        .unwrap_err(),
        HubError::Denied(Denied::ForbiddenVault(v_forbidden))
    );
    assert_eq!(manifest.calls.load(Ordering::SeqCst), 0);
    assert_eq!(memory_feed.calls.load(Ordering::SeqCst), 0);
    assert_eq!(blob_reader.calls.load(Ordering::SeqCst), 0);

    // Allowed sync spoke gets manifest, memory sync tombstones, and blob stream.
    assert_send(hub.list_documents(&sync_caller, ManifestQuery::new(VaultSelector::all())));
    assert_send(hub.list_memory_sync(&sync_caller, MemorySyncQuery::new(VaultSelector::all())));
    assert_send(hub.open_blob(&sync_caller, digest));

    let page = hub
        .list_documents(
            &sync_caller,
            ManifestQuery::new(VaultSelector::only([v_ok.clone()])),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].document_id, "doc-sync-1");

    let mem_page = hub
        .list_memory_sync(
            &sync_caller,
            MemorySyncQuery::new(VaultSelector::only([v_ok])),
        )
        .await
        .unwrap();
    assert_eq!(mem_page.items.len(), 1);
    assert_eq!(mem_page.items[0].status, MemorySyncStatus::Forgotten);
    assert_eq!(
        mem_page.watermark.as_ref().map(Cursor::as_str),
        Some("wm-1")
    );
    assert_eq!(
        memory_feed.last_caller.lock().unwrap().as_ref(),
        Some(sync_caller.client())
    );

    let mut download = hub.open_blob(&sync_caller, digest).await.unwrap();
    assert_eq!(download.size_bytes, 5);
    let mut out = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut download.stream, &mut out)
        .await
        .unwrap();
    assert_eq!(out, b"hello");

    let entries = audit2.entries();
    assert_eq!(entries.len(), 8);
    assert_eq!(entries[5].operation, "list_documents");
    assert_eq!(entries[5].result_ids, vec!["doc-sync-1"]);
    assert_eq!(entries[6].operation, "list_memory_sync");
    assert_eq!(entries[6].result_ids, vec!["m-sync-1"]);
    assert_eq!(entries[7].operation, "blob_download");
    assert_eq!(entries[7].result_ids, vec![digest.to_hex()]);
}

#[tokio::test(start_paused = true)]
async fn hub_open_blob_propagates_not_found_and_uses_upload_timeout() {
    let digest = sample_digest();
    let sync_caller = Principal::from_authenticated(
        ClientId::new("sync-spoke").unwrap(),
        Grant::spoke_sync(
            VaultSelector::all(),
            GrantableSensitivity::SENSITIVE,
            VaultSelector::all(),
        ),
    );
    let audit = Arc::new(FakeAudit::default());
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Err(HubError::NotFound),
            }),
            recall: Arc::new(FakeRecall {
                result: Ok(ListPage::new(Vec::new(), None)),
            }),
        },
        audit.clone(),
    )
    .settings(HubSettings {
        request_timeout: Duration::from_millis(200),
        upload_timeout: Duration::from_secs(5),
    })
    .with_sync(SyncPorts {
        manifest: Arc::new(FakeManifest {
            result: Ok(ListPage::new(Vec::new(), None)),
            calls: AtomicUsize::new(0),
        }),
        memory_feed: Arc::new(FakeMemorySyncFeed::new(Ok(MemorySyncPage {
            items: Vec::new(),
            next_cursor: None,
            watermark: None,
            omitted: 0,
            scope_summary: MemorySyncScopeSummary {
                include_personal_memory: true,
                accessible_vaults: Vec::new(),
            },
        }))),
        blobs: Arc::new(FakeBlobReader {
            bytes: Some(b"ok".to_vec()),
            delay: Some(Duration::from_secs(2)),
            calls: AtomicUsize::new(0),
        }),
    })
    .build();

    let dl = hub.open_blob(&sync_caller, digest).await.unwrap();
    assert_eq!(dl.size_bytes, 2);

    let missing_hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Err(HubError::NotFound),
            }),
            recall: Arc::new(FakeRecall {
                result: Ok(ListPage::new(Vec::new(), None)),
            }),
        },
        audit.clone(),
    )
    .with_sync(SyncPorts {
        manifest: Arc::new(FakeManifest {
            result: Ok(ListPage::new(Vec::new(), None)),
            calls: AtomicUsize::new(0),
        }),
        memory_feed: Arc::new(FakeMemorySyncFeed::new(Ok(MemorySyncPage {
            items: Vec::new(),
            next_cursor: None,
            watermark: None,
            omitted: 0,
            scope_summary: MemorySyncScopeSummary {
                include_personal_memory: true,
                accessible_vaults: Vec::new(),
            },
        }))),
        blobs: Arc::new(FakeBlobReader {
            bytes: None,
            delay: None,
            calls: AtomicUsize::new(0),
        }),
    })
    .build();
    assert_eq!(
        missing_hub
            .open_blob(&sync_caller, digest)
            .await
            .unwrap_err(),
        HubError::NotFound
    );
    assert_eq!(audit.entries()[0].outcome, AuditOutcome::Ok);
    assert_eq!(audit.entries()[1].outcome, AuditOutcome::NotFound);
}

#[tokio::test]
async fn withdraw_proposal_allows_revise_only_client_and_blocks_read_only() {
    let audit = Arc::new(FakeAudit::default());
    let queue = Arc::new(FakeReviewQueue::new());
    let vault = VaultId::new("work").unwrap();
    let existing = MemoryFact {
        id: MemoryId::new("mem-1").unwrap(),
        statement: "Use SQLite WAL".to_owned(),
        kind: FactKind::Decision,
        scope: FactScope::Space(vault.clone()),
        validity: Validity::default(),
        evidence: Vec::new(),
        provenance: Provenance {
            instance: test_instance_id(),
            client: None,
            trust: Trust::Owner,
            observed_at: Utc::now(),
        },
    };
    let hub = Hub::builder(
        test_instance_id(),
        ReadPorts {
            search: Arc::new(FakeSearch::with_mode(SearchMode::Ok(SearchPage::ok(
                Vec::new(),
            )))),
            reader: Arc::new(FakeReader {
                result: Ok(ListPage::new(Vec::new(), None)),
            }),
            recall: Arc::new(FakeRecall {
                result: Ok(ListPage::new(vec![existing], None)),
            }),
        },
        audit.clone(),
    )
    .with_memory_writes(MemoryWritePorts {
        queue: Arc::clone(&queue) as Arc<dyn ReviewQueue>,
        provenance: Arc::new(FakeProvenance {
            trust: Trust::Owner,
            calls: AtomicUsize::new(0),
        }),
        writer: None,
    })
    .build();

    let revise_only = Principal::from_authenticated(
        ClientId::new("revise-client").unwrap(),
        Grant::builder()
            .read_vaults(VaultSelector::only([vault.clone()]))
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .write_vaults(VaultSelector::only([vault]))
            .capabilities(CapabilitySet::single(Capability::Recall).with(Capability::Revise))
            .build()
            .unwrap(),
    );
    let receipt = hub
        .revise(
            &revise_only,
            ReviseRequest::new(
                OperationId::new("op-rev-1").unwrap(),
                MemoryId::new("mem-1").unwrap(),
                RevisionAction::Forget,
                Some("stale".to_owned()),
                Vec::new(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let proposal_id = match receipt.disposition {
        ProposalDisposition::Queued { proposal_id, .. } => proposal_id,
        other => panic!("expected queued revision, got {other:?}"),
    };

    // Recall | Revise client (no Propose capability) can withdraw its own revision proposal.
    let withdrawn = hub
        .withdraw_proposal(&revise_only, proposal_id.clone())
        .await
        .unwrap();
    assert!(withdrawn.withdrawn);
    assert_eq!(withdrawn.state, ProposalState::Rejected);

    // Read-only client cannot withdraw proposals.
    let read_only = Principal::from_authenticated(
        ClientId::new("reader").unwrap(),
        Grant::read_only(VaultSelector::all(), GrantableSensitivity::PERSONAL),
    );
    assert_eq!(
        hub.withdraw_proposal(&read_only, proposal_id)
            .await
            .unwrap_err(),
        HubError::Denied(Denied::MissingCapability(Capability::Propose))
    );
}
