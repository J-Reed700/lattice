//! The [`Hub`] façade and its single cross-cutting execution guard.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::domain::{
    AuditEntry, AuditOutcome, Audited, ClientId, Cursor, HubError, HubResult, ListPage, MemoryFact,
    Passage, PassageQuery, Principal, RecallQuery, SearchPage, SourceRef, SourceText,
    VaultSelector, DEFAULT_REQUEST_TIMEOUT,
};
use crate::policy::{Action, Permit, Policy, Read, Recall, Search};
use crate::ports::{AuditLog, MemoryRecall, PassageSearch, SourceReader};
use crate::use_cases::{ReadSource, RecallMemory, SearchKnowledge};

/// Runtime settings for [`Hub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubSettings {
    /// Deadline applied to each hub operation so stalled queries release
    /// worker tasks promptly.
    pub request_timeout: Duration,
}

impl Default for HubSettings {
    fn default() -> Self {
        Self {
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }
}

/// Cheaply cloneable façade exposing memory hub operations.
///
/// Holds no lock across `.await`. Every public method funnels through
/// [`Hub::guarded`], enforcing policy checks, deadlines, and audit logging
/// (including cancellation auditing via a `Drop` guard).
#[derive(Clone)]
pub struct Hub {
    policy: Policy,
    search: Arc<SearchKnowledge>,
    read: Arc<ReadSource>,
    recall: Arc<RecallMemory>,
    audit: Arc<dyn AuditLog>,
    settings: HubSettings,
}

impl Hub {
    /// Constructs a [`Hub`] from concrete read ports, audit sink, and settings.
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
            recall: Arc::new(RecallMemory::new(recall)),
            audit,
            settings,
        }
    }

    /// Constructs a [`Hub`] with [`HubSettings::default`].
    pub fn with_defaults(
        search: Arc<dyn PassageSearch>,
        reader: Arc<dyn SourceReader>,
        recall: Arc<dyn MemoryRecall>,
        audit: Arc<dyn AuditLog>,
    ) -> Self {
        Self::new(search, reader, recall, audit, HubSettings::default())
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

    /// Single cross-cutting path: permit → deadline → audit (with `Drop`
    /// guard recording [`AuditOutcome::Cancelled`] if dropped mid-flight).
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
        let started_at = Instant::now();
        let client_id = who.client().clone();
        let operation = A::OPERATION_NAME;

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

        let result = match tokio::time::timeout(self.settings.request_timeout, run(permit)).await {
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
