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
    AuditEntry, AuditOutcome, Capability, CapabilitySet, ClientId, Cursor, Degradation, Denied,
    DeniedReason, DocumentRef, FactKind, FactScope, Grant, GrantableSensitivity, HubError,
    HubResult, InstanceId, ListPage, Locator, MemoryFact, MemoryId, Passage, PassageId,
    PassageQuery, Principal, Provenance, RecallQuery, SearchPage, SourceRef, SourceText, Trust,
    Validity, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{AuditLog, MemoryRecall, PassageSearch, SourceReader};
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
