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
    AuditEntry, AuditOutcome, BlobPresence, Capability, CapabilitySet, ClientId, ContentDigest,
    Cursor, Degradation, Denied, DeniedReason, DocumentRef, FactKind, FactScope, Grant,
    GrantableSensitivity, HubError, HubResult, ImportFilename, ImportMeta, ImportReceipt,
    ImportRequest, InstanceId, ListPage, Locator, MemoryFact, MemoryId, Passage, PassageId,
    PassageQuery, Principal, Provenance, RecallQuery, SearchPage, SourceRef, SourceText,
    StagedBlob, Trust, Validity, VaultId, VaultSelector, DEFAULT_UPLOAD_TIMEOUT,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{
    AuditLog, BlobStaging, BlobStream, Ingestor, MemoryRecall, PassageSearch, SourceReader,
};
use lattice_hub::{Hub, HubSettings};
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
}

fn build_hub(
    search: Arc<FakeSearch>,
    reader: Arc<FakeReader>,
    recall: Arc<FakeRecall>,
    audit: Arc<FakeAudit>,
    timeout: Duration,
) -> Hub {
    Hub::new(
        search,
        reader,
        recall,
        audit,
        HubSettings {
            request_timeout: timeout,
            upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
        },
    )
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
    let hub = Hub::new(
        search,
        reader,
        recall,
        audit.clone(),
        HubSettings {
            request_timeout: Duration::from_secs(5),
            upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
        },
    );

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
        _scope: &EffectiveScope,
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
        _scope: &EffectiveScope,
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
    let hub = Hub::new(
        search,
        reader,
        recall,
        audit.clone(),
        HubSettings {
            request_timeout: Duration::from_secs(5),
            upload_timeout: Duration::from_secs(60),
        },
    )
    .with_blob_staging(staging.clone())
    .with_ingestor(ingestor.clone());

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
    let hub = Hub::new(
        search,
        reader,
        recall,
        audit.clone(),
        HubSettings {
            request_timeout: Duration::from_millis(200),
            upload_timeout: Duration::from_secs(5),
        },
    )
    .with_blob_staging(staging);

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
