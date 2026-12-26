//! One compaction run, from snapshot to commit (design:
//! `docs/design/2026-09-19-conversation-memory.md` §7): boundary selection,
//! the batch loop, the candidate ledger and the single commit.

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex as SyncMutex;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use lattice_core::application::ports::conversation_memory::ConversationMemoryPort;
use lattice_core::application::ports::LLMPort;
use lattice_core::domain::conversation::memory::{
    MemoryCommit, MemoryItem, MemorySnapshot, MemoryState, SourceMessage, SuppressedSpan,
    SuppressionsByMessage,
};
use lattice_core::shared::error::Result;

use super::segment::SourceSegment;
use super::{
    CompactionConfig, CompactionError, CompactionOutcome, CompactionRequest, CompactionStatus,
    CompactionTrigger, Deadline, TokenCounter, MAX_COMMIT_CONFLICT_RETRIES,
};

mod attempt;
mod reads;

/// Extraction and compaction for one application.
///
/// Holds the per-conversation single-flight slots, so one instance is shared by
/// every caller. Two instances would each hold their own slots and the lock
/// would mean nothing.
pub struct CompactionJob {
    memory: Arc<dyn ConversationMemoryPort>,
    utility_llm: Arc<dyn LLMPort>,
    count_tokens: TokenCounter,
    config: CompactionConfig,
    slots: Arc<CompactionSlots>,
    spoke_trigger: Option<Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>>,
}

/// Privacy-safe timing for one compaction phase. A drop without `finish` means
/// the future was cancelled while the phase was running.
struct PhaseTiming {
    conversation_id: String,
    phase: &'static str,
    started: Instant,
    finished: bool,
}

impl PhaseTiming {
    fn start(conversation_id: &str, phase: &'static str) -> Self {
        info!(conversation_id, phase, "Memory compaction phase started");
        Self {
            conversation_id: conversation_id.to_string(),
            phase,
            started: Instant::now(),
            finished: false,
        }
    }

    fn finish(mut self, outcome: &'static str) {
        info!(
            conversation_id = %self.conversation_id,
            phase = self.phase,
            outcome,
            elapsed_ms = self.started.elapsed().as_millis() as u64,
            "Memory compaction phase finished"
        );
        self.finished = true;
    }

    /// Time `work` as one phase. The timing is held across the await, so
    /// dropping this future still logs the interruption.
    async fn timed<T, E>(
        conversation_id: &str,
        phase: &'static str,
        work: impl Future<Output = std::result::Result<T, E>>,
    ) -> std::result::Result<T, E> {
        let timing = Self::start(conversation_id, phase);
        let result = work.await;
        timing.finish(if result.is_ok() { "completed" } else { "error" });
        result
    }
}

impl Drop for PhaseTiming {
    fn drop(&mut self) {
        if !self.finished {
            warn!(
                conversation_id = %self.conversation_id,
                phase = self.phase,
                outcome = "cancelled_or_interrupted",
                elapsed_ms = self.started.elapsed().as_millis() as u64,
                "Memory compaction phase interrupted"
            );
        }
    }
}

/// The per-conversation single-flight slots. Process-wide, so the exclusion
/// holds, and kept apart from the job because its models and token counter
/// are per-turn values. Build once, in DI, and hand the same `Arc` to every
/// job.
#[derive(Default)]
pub struct CompactionSlots {
    /// One async mutex per conversation. Different conversations never wait on
    /// each other; the same conversation never compacts twice at once.
    slots: SyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// Active manual `/compact` cancellation tokens keyed by conversation id.
    /// Monotonic ids ensure dropping one run's guard never removes another run's
    /// token.
    manual_tokens: SyncMutex<HashMap<String, Vec<(u64, CancellationToken)>>>,
    next_token_id: AtomicU64,
}

/// RAII registration for a manual `/compact` cancellation token. Dropping it
/// removes only this run's token from [`CompactionSlots`].
pub struct ManualCompactionCancelGuard {
    slots: Arc<CompactionSlots>,
    conversation_id: String,
    token_id: u64,
    token: CancellationToken,
}

impl ManualCompactionCancelGuard {
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for ManualCompactionCancelGuard {
    fn drop(&mut self) {
        let mut tokens = self.slots.manual_tokens.lock();
        if let Some(entries) = tokens.get_mut(&self.conversation_id) {
            entries.retain(|(id, _)| *id != self.token_id);
            if entries.is_empty() {
                tokens.remove(&self.conversation_id);
            }
        }
    }
}

impl CompactionSlots {
    /// Register a child cancellation token for a manual `/compact` run so the
    /// UI Cancel button can signal it immediately without affecting automatic
    /// or other conversations' compactions.
    pub fn register_manual_cancel(
        self: &Arc<Self>,
        conversation_id: &str,
        parent: &CancellationToken,
    ) -> ManualCompactionCancelGuard {
        let token = parent.child_token();
        let token_id = self.next_token_id.fetch_add(1, Ordering::Relaxed);
        self.manual_tokens
            .lock()
            .entry(conversation_id.to_string())
            .or_default()
            .push((token_id, token.clone()));
        ManualCompactionCancelGuard {
            slots: Arc::clone(self),
            conversation_id: conversation_id.to_string(),
            token_id,
            token,
        }
    }

    /// Cancel all in-flight or queued manual `/compact` runs for
    /// `conversation_id`. Returns `true` if at least one active run was
    /// signalled.
    pub fn cancel_manual(&self, conversation_id: &str) -> bool {
        let tokens = self.manual_tokens.lock();
        let Some(entries) = tokens.get(conversation_id) else {
            return false;
        };
        let mut cancelled = false;
        for (_, token) in entries {
            token.cancel();
            cancelled = true;
        }
        cancelled
    }

    /// Drop the slot when the releasing call was the last holder.
    ///
    /// A strong count of two means only the map and this guard hold it, so no
    /// waiter can lose its place; anyone arriving later inserts a fresh slot.
    fn release(&self, conversation_id: &str, slot: Arc<AsyncMutex<()>>) {
        let mut slots = self.slots.lock();
        if slots
            .get(conversation_id)
            .is_some_and(|existing| Arc::strong_count(existing) == 2)
        {
            slots.remove(conversation_id);
        }
        drop(slot);
    }
}

/// RAII lease over a conversation's compaction slot so dropping an in-flight
/// [`CompactionJob::run`] future across any `.await` still removes the entry
/// from [`CompactionSlots`].
struct SlotGuard<'a> {
    slots: &'a CompactionSlots,
    conversation_id: String,
    slot: Option<Arc<AsyncMutex<()>>>,
}

impl<'a> SlotGuard<'a> {
    fn acquire(slots: &'a CompactionSlots, conversation_id: &str) -> Self {
        let slot = slots
            .slots
            .lock()
            .entry(conversation_id.to_string())
            .or_default()
            .clone();
        Self {
            slots,
            conversation_id: conversation_id.to_string(),
            slot: Some(slot),
        }
    }

    fn mutex(&self) -> Option<&Arc<AsyncMutex<()>>> {
        self.slot.as_ref()
    }

    fn release(mut self) {
        if let Some(slot) = self.slot.take() {
            self.slots.release(&self.conversation_id, slot);
        }
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            self.slots.release(&self.conversation_id, slot);
        }
    }
}

impl CompactionJob {
    /// A job with its own private slots, for tests and one-off use; production
    /// goes through [`Self::with_slots`].
    pub fn new(
        memory: Arc<dyn ConversationMemoryPort>,
        utility_llm: Arc<dyn LLMPort>,
        count_tokens: TokenCounter,
        config: CompactionConfig,
    ) -> Self {
        Self::with_slots(
            memory,
            utility_llm,
            count_tokens,
            config,
            Arc::new(CompactionSlots::default()),
        )
    }

    /// A job sharing process-wide slots with every other job.
    pub fn with_slots(
        memory: Arc<dyn ConversationMemoryPort>,
        utility_llm: Arc<dyn LLMPort>,
        count_tokens: TokenCounter,
        config: CompactionConfig,
        slots: Arc<CompactionSlots>,
    ) -> Self {
        Self {
            memory,
            utility_llm,
            count_tokens,
            config,
            slots,
            spoke_trigger: None,
        }
    }

    /// Notifies `trigger` after newly extracted memory items commit.
    #[must_use]
    pub fn with_spoke_trigger(
        mut self,
        trigger: Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>,
    ) -> Self {
        self.spoke_trigger = Some(trigger);
        self
    }

    pub fn config(&self) -> &CompactionConfig {
        &self.config
    }

    /// Extract memory from unprocessed source and publish one new revision.
    ///
    /// Takes the conversation's single-flight slot, reads one snapshot, pages
    /// the unprocessed range, extracts and reviews it batch by batch, folds the
    /// working summary, and commits once. On failure nothing is written except
    /// the error code on the state row.
    ///
    /// # Errors
    ///
    /// Any [`CompactionError`], converted to an [`AppError`]. All of them leave
    /// the previously committed memory usable and the watermark where it was.
    pub async fn run(
        &self,
        conversation_id: &str,
        request: CompactionRequest,
    ) -> Result<CompactionOutcome> {
        let slot_guard = SlotGuard::acquire(&self.slots, conversation_id);
        let operation_id = request
            .operation_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let outcome = {
            let Some(slot) = slot_guard.mutex() else {
                return Err(lattice_core::shared::error::AppError::InternalError(
                    "Compaction slot missing after acquisition".into(),
                ));
            };
            // Cancellation while queued must release the slot rather than wait
            // for a run that is no longer wanted.
            let guard = match &request.cancellation {
                Some(token) => tokio::select! {
                    biased;
                    _ = token.cancelled() => None,
                    guard = slot.lock() => Some(guard),
                },
                None => Some(slot.lock().await),
            };
            match guard {
                None => Err(CompactionError::Cancelled),
                Some(_held) => {
                    // The deadline starts when the work does. Waiting behind
                    // another compaction of the same conversation is not this
                    // run's fault, and charging it would fail the queued request
                    // for a reason the user cannot see.
                    let deadline =
                        Deadline::new(self.config.deadline, request.cancellation.clone())
                            .for_conversation(request.trigger.priority(), conversation_id);
                    self.run_pages(conversation_id, &request, &operation_id, &deadline)
                        .await
                }
            }
        };
        slot_guard.release();

        match outcome {
            Ok(outcome) => Ok(outcome),
            // A cancellation is a user decision, not a fault: recording it would
            // show the conversation as broken in the memory details view.
            Err(CompactionError::Cancelled) => Err(CompactionError::Cancelled.into()),
            Err(error) => {
                let code = error.code();
                if let Err(write) = self.memory.record_memory_error(conversation_id, code).await {
                    warn!(
                        conversation_id,
                        code,
                        error = %write,
                        "Could not record the memory error code"
                    );
                }
                Err(error.into())
            }
        }
    }

    /// [`Self::run_with_retry`], continuing across pages for background
    /// consolidation refolds and for manual `/compact` runs on multi-page
    /// transcripts until caught up or cancelled. Each page commits on its own,
    /// so stopping early loses nothing.
    async fn run_pages(
        &self,
        conversation_id: &str,
        request: &CompactionRequest,
        operation_id: &str,
        deadline: &Deadline,
    ) -> std::result::Result<CompactionOutcome, CompactionError> {
        let started = Instant::now();
        let mut outcome = self
            .run_with_retry(conversation_id, request, operation_id, deadline)
            .await?;
        let mut last_page = started.elapsed();
        let mut page = 1usize;
        let more_pages = |outcome: &CompactionOutcome| match request.trigger {
            CompactionTrigger::Maintenance => outcome.refold_pending,
            CompactionTrigger::Manual => {
                outcome.status == CompactionStatus::Partial && outcome.rejection_code.is_none()
            }
            CompactionTrigger::Automatic => false,
        };
        while more_pages(&outcome)
            && deadline
                .left()
                .is_none_or(|left| left >= last_page.saturating_mul(2))
        {
            if deadline.check().is_err() {
                break;
            }
            page += 1;
            let started = Instant::now();
            // Its own idempotency key: under the run's, the commit would be
            // taken for a retry of the first page and not applied.
            let page_operation = format!("{operation_id}/refold-{page}");
            let mut next = match self
                .run_with_retry(conversation_id, request, &page_operation, deadline)
                .await
            {
                Ok(next) => next,
                Err(CompactionError::DeadlineExceeded(_) | CompactionError::Cancelled) => break,
                Err(other) => return Err(other),
            };
            // A page that neither advanced the watermark nor moved the summary
            // boundary made no progress, and asking again would only repeat it.
            let progressed = next.processed_through_sequence > outcome.processed_through_sequence
                || next.boundary_message_id != outcome.boundary_message_id;
            if next.status == CompactionStatus::NothingToCompact {
                if outcome.status == CompactionStatus::Partial && outcome.rejection_code.is_none() {
                    outcome.status = CompactionStatus::Committed;
                    outcome.resume_after_sequence = None;
                }
                break;
            }
            if !progressed {
                break;
            }
            next.review_degraded |= outcome.review_degraded;
            next.segments_submitted += outcome.segments_submitted;
            next.extraction_calls += outcome.extraction_calls;
            next.repaired_batches += outcome.repaired_batches;
            next.review_calls += outcome.review_calls;
            next.conflicts_recorded += outcome.conflicts_recorded;
            next.commit_conflict_retries += outcome.commit_conflict_retries;
            outcome = next;
            last_page = started.elapsed();
        }
        Ok(outcome)
    }

    /// One fresh-snapshot retry after a commit conflict (§11.2).
    async fn run_with_retry(
        &self,
        conversation_id: &str,
        request: &CompactionRequest,
        operation_id: &str,
        deadline: &Deadline,
    ) -> std::result::Result<CompactionOutcome, CompactionError> {
        let mut retries = 0usize;
        loop {
            match self
                .attempt(conversation_id, request, operation_id, deadline, retries)
                .await
            {
                Err(CompactionError::Commit(error))
                    if error.is_retryable() && retries < MAX_COMMIT_CONFLICT_RETRIES =>
                {
                    retries += 1;
                    warn!(
                        conversation_id,
                        code = error.code(),
                        "Memory commit conflicted — one retry from a fresh snapshot"
                    );
                    deadline.check()?;
                }
                other => return other,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Summary refold
// ---------------------------------------------------------------------------

/// Where the working summary's coverage ends, never past the watermark.
/// Usually behind it, since the summary moves only when a run folds it
/// ([`FoldTarget`]); with no summary the next fold starts from the beginning.
/// A summary whose boundary cannot be placed is trusted to reach the
/// watermark.
fn summary_resume_point(snapshot: &MemorySnapshot, start_after: i64) -> i64 {
    snapshot.summary_covers_through().min(start_after)
}

/// What a run does with the working summary. The prompt opens its verbatim
/// window where the summary ends, so consolidation refolds only when the
/// turn's prompt asked; `/compact` and the compaction a turn waits on fold
/// everything they extract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoldTarget {
    /// Leave the summary as it is; extraction moves on without it.
    Keep,
    /// Refold through this sequence.
    Through(i64),
    /// Fold everything this run extracts.
    Extracted,
}

impl FoldTarget {
    /// The fold `request` asks for, with the summary covering through `covered`.
    fn for_run(request: &CompactionRequest, covered: i64) -> Self {
        match (request.summary_refold, request.trigger) {
            (Some(refold), _) if refold.is_needed(covered) => {
                Self::Through(refold.through_sequence)
            }
            (Some(_), _) | (None, CompactionTrigger::Maintenance) => Self::Keep,
            (None, CompactionTrigger::Manual | CompactionTrigger::Automatic) => Self::Extracted,
        }
    }

    /// The end of the source below the watermark this fold reads back, after
    /// `covered` and through at most `start_after`, or `None` when it reads
    /// none. Earlier runs extracted it; a fold reads it again, never
    /// re-extracts it.
    fn below_watermark(self, covered: i64, start_after: i64) -> Option<i64> {
        let through = match self {
            Self::Keep => return None,
            Self::Through(through) => through.min(start_after),
            Self::Extracted => start_after,
        };
        Some(through).filter(|through| *through > covered)
    }

    /// Where the fold ends once extraction accepted through
    /// `accepted_through`, or `None` when the summary stays as it is. It never
    /// runs past the watermark: a message beyond it has no memory record, and
    /// the window has to keep carrying it verbatim.
    fn end(self, covered: i64, accepted_through: i64) -> Option<i64> {
        let end = match self {
            Self::Keep => return None,
            Self::Through(through) => through.min(accepted_through),
            Self::Extracted => accepted_through,
        };
        Some(end).filter(|end| *end > covered)
    }
}

/// `messages` with every span the user forgot replaced by a marker.
///
/// Only the copies handed to the summariser change; the transcript and the ids
/// recorded on the commit do not.
fn redact_forgotten(
    messages: Vec<SourceMessage>,
    suppressed: &[SuppressedSpan],
) -> Vec<SourceMessage> {
    if suppressed.is_empty() {
        return messages;
    }
    let forgotten = SuppressionsByMessage::new(suppressed);
    messages
        .into_iter()
        .map(|mut message| {
            if let Cow::Owned(redacted) = forgotten.redact(&message.id, &message.content) {
                message.content = redacted;
            }
            message
        })
        .collect()
}

/// One page of `(summary boundary, fold end]` below the watermark: source the
/// ledger covers and the summary is to cover. It is folded, never
/// re-extracted.
struct Refold {
    /// Everything read, eligible or not. The last message is where the new
    /// summary ends, so the next refold starts after it.
    read: Vec<SourceMessage>,
    /// The read reached the end it was asked for, so fresh source can follow
    /// it into the same fold without leaving a gap.
    finished: bool,
    /// There is something to write: eligible source, or an earlier summary to
    /// carry forward to a later boundary. Without either the range holds only
    /// failed outputs, and a conversation in that state does not refold.
    foldable: bool,
}

impl Refold {
    fn none() -> Self {
        Self {
            read: Vec::new(),
            finished: true,
            foldable: false,
        }
    }

    /// The message the refolded summary ends on, when there is one to write.
    fn boundary(&self) -> Option<&SourceMessage> {
        if self.foldable {
            self.read.last()
        } else {
            None
        }
    }

    fn eligible(&self) -> Vec<SourceMessage> {
        self.read
            .iter()
            .filter(|message| message.is_eligible_source())
            .cloned()
            .collect()
    }
}

/// What one paged read returned.
struct RangeRead {
    messages: Vec<SourceMessage>,
    /// Sequence the read got through.
    cursor: i64,
    /// The work cap stopped the read, rather than the range running out.
    capped: bool,
}

// ---------------------------------------------------------------------------
// Candidate ledger
// ---------------------------------------------------------------------------

/// Keep the watermark before everything in `batch`.
///
/// Sequences are never reused, so one below the batch's first sequence covers
/// every message ahead of it and nothing inside it.
fn hold_before(batch: &[SourceSegment], start_after: i64, current: i64) -> i64 {
    batch
        .first()
        .map(|segment| segment.sequence.saturating_sub(1))
        .unwrap_or(current)
        .max(start_after)
        .min(current)
}

/// The in-memory ledger a run builds before it commits anything.
///
/// It exists because a run can extract in several batches and a later batch must
/// see what an earlier one decided. It also keeps the one bookkeeping rule the
/// repository cannot: a transition against an item this same run added has no
/// row to update yet, so it rewrites the pending insert instead of emitting an
/// `UPDATE` that would quietly match nothing.
struct CandidateLedger {
    active: Vec<MemoryItem>,
    inserts: Vec<MemoryItem>,
    updates: Vec<MemoryItem>,
}

impl CandidateLedger {
    fn new(active: Vec<MemoryItem>) -> Self {
        Self {
            active,
            inserts: Vec::new(),
            updates: Vec::new(),
        }
    }

    fn active(&self) -> &[MemoryItem] {
        &self.active
    }

    fn absorb(&mut self, commit: MemoryCommit) {
        for item in commit.inserts {
            self.active.push(item.clone());
            self.inserts.push(item);
        }
        for item in commit.updates {
            if let Some(pending) = self
                .inserts
                .iter_mut()
                .find(|existing| existing.id == item.id)
            {
                *pending = item.clone();
            } else if let Some(previous) = self
                .updates
                .iter_mut()
                .find(|existing| existing.id == item.id)
            {
                *previous = item.clone();
            } else {
                self.updates.push(item.clone());
            }
            self.active.retain(|existing| existing.id != item.id);
            if item.state == MemoryState::Active {
                self.active.push(item);
            }
        }
    }

    /// Labels of the items that will reach every prompt. The summariser is shown
    /// these so it does not re-author them as its own authoritative list (§15).
    fn mandatory_labels(&self, conversation_id: &str) -> Vec<String> {
        self.active
            .iter()
            .filter(|item| item.conversation_id == conversation_id && item.is_mandatory_now())
            .map(|item| item.label.clone())
            .collect()
    }

    fn into_changes(self) -> (Vec<MemoryItem>, Vec<MemoryItem>) {
        (self.inserts, self.updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use lattice_core::application::ports::conversation_memory::{
        CommittedMemorySnapshot, MemoryCommitCandidate, MemoryCommitError,
        MemoryCommitPreconditions, ResolvedSpan, SourcePage, SourceReadLimits, SourceSpanRef,
    };
    use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
    use lattice_core::domain::conversation::memory::{
        ConversationMemoryState, MemoryItem, MemorySnapshot, SuppressedSpan,
    };
    use lattice_core::shared::error::AppError;
    use tokio::sync::Notify;

    struct BlockingMemory {
        started: Arc<Notify>,
    }

    #[async_trait]
    impl ConversationMemoryPort for BlockingMemory {
        async fn load_snapshot(&self, _conversation_id: &str) -> Result<MemorySnapshot> {
            self.started.notify_one();
            std::future::pending::<()>().await;
            unreachable!()
        }

        async fn page_source_messages(
            &self,
            _: &str,
            _: i64,
            _: i64,
            _: SourceReadLimits,
        ) -> Result<SourcePage> {
            unreachable!()
        }

        async fn page_recent_source_messages(
            &self,
            _: &str,
            _: i64,
            _: i64,
            _: SourceReadLimits,
        ) -> Result<SourcePage> {
            unreachable!()
        }

        async fn read_source_spans(
            &self,
            _: &str,
            _: &[SourceSpanRef],
            _: SourceReadLimits,
        ) -> Result<Vec<ResolvedSpan>> {
            unreachable!()
        }

        async fn suppressed_spans(&self, _: &str, _: &[String]) -> Result<Vec<SuppressedSpan>> {
            unreachable!()
        }

        async fn forgotten_labels(&self, _: &str) -> Result<Vec<String>> {
            unreachable!()
        }

        async fn commit_memory(
            &self,
            _: &MemoryCommitPreconditions,
            _: &MemoryCommitCandidate,
        ) -> std::result::Result<CommittedMemorySnapshot, MemoryCommitError> {
            unreachable!()
        }

        async fn record_memory_error(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }

        async fn mark_rebuild_required(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }

        async fn page_inactive_items(&self, _: &str, _: i64, _: i64) -> Result<Vec<MemoryItem>> {
            Ok(Vec::new())
        }

        async fn load_state(&self, _: &str) -> Result<ConversationMemoryState> {
            Err(AppError::NotFound("unused".into()))
        }
    }

    struct DummyLlm;

    #[async_trait]
    impl lattice_core::application::ports::CompletionPort for DummyLlm {
        async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
            unreachable!()
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    impl lattice_core::application::ports::ModelCapabilities for DummyLlm {
        fn model_name(&self) -> &str {
            "dummy"
        }

        fn max_context_tokens(&self) -> usize {
            8192
        }

        fn enforces(
            &self,
            _schema: &lattice_core::application::services::model_contract::shape::Schema,
        ) -> bool {
            false
        }
    }

    impl lattice_core::application::ports::TokenCounting for DummyLlm {
        fn count_tokens(&self, text: &str) -> usize {
            text.split_whitespace().count()
        }
    }

    impl lattice_core::application::ports::BackendTelemetry for DummyLlm {}

    impl lattice_core::application::ports::PromptCacheControl for DummyLlm {}

    #[tokio::test]
    async fn dropping_in_flight_run_future_removes_conversation_from_slots() {
        let started = Arc::new(Notify::new());
        let slots = Arc::new(CompactionSlots::default());
        let job = CompactionJob::with_slots(
            Arc::new(BlockingMemory {
                started: Arc::clone(&started),
            }),
            Arc::new(DummyLlm),
            Arc::new(|text: &str| text.split_whitespace().count()),
            CompactionConfig::default(),
            Arc::clone(&slots),
        );

        let mut run_future = Box::pin(job.run(
            "conv-drop-leak-test",
            CompactionRequest {
                trigger: CompactionTrigger::Maintenance,
                summary_refold: None,
                operation_id: None,
                keep_recent_messages: None,
                cancellation: None,
            },
        ));

        tokio::select! {
            _ = &mut run_future => unreachable!("BlockingMemory never completes"),
            () = started.notified() => {}
        }
        assert!(
            slots.slots.lock().contains_key("conv-drop-leak-test"),
            "slot must be present while run() is in flight"
        );

        drop(run_future);
        assert!(
            !slots.slots.lock().contains_key("conv-drop-leak-test"),
            "dropping in-flight run() future must release the slot from CompactionSlots"
        );
    }
}
