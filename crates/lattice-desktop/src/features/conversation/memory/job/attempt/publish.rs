//! The run's single commit, and the report of what it did.
use tracing::info;

use lattice_core::application::ports::conversation_memory::{
    CommittedMemorySnapshot, MemoryCommitCandidate, MemoryCommitPreconditions, SummaryUpdate,
};
use lattice_core::domain::conversation::memory::MemoryCommit;

use crate::features::conversation::memory::prompts::{validator_version, EXTRACTOR_PROMPT_VERSION};
use crate::features::conversation::memory::{CompactionError, CompactionOutcome, CompactionStatus};

use super::super::{CompactionJob, PhaseTiming};
use super::extraction::{Extraction, Tally};
use super::fold::Fold;
use super::source::Reading;

/// How one attempt is named on its commit and in its outcome.
pub(super) struct AttemptLabels<'a> {
    pub(super) conversation_id: &'a str,
    pub(super) operation_id: &'a str,
    pub(super) operation: &'static str,
    pub(super) commit_conflict_retries: usize,
}

impl CompactionJob {
    /// Commit what the run decided and describe it to the caller.
    pub(super) async fn publish(
        &self,
        labels: AttemptLabels<'_>,
        reading: &Reading,
        extraction: Extraction,
        fold: Fold<'_>,
    ) -> std::result::Result<CompactionOutcome, CompactionError> {
        let Extraction { ledger, tally } = extraction;
        let summary_text = fold
            .summary
            .as_ref()
            .map(|summary| summary.text.clone())
            .filter(|text| !text.is_empty());
        let (inserts, updates) = ledger.into_changes();
        let commit = MemoryCommit {
            inserts,
            updates,
            summary: summary_text.clone(),
            processed_through_sequence: tally.accepted_through,
        };
        let summary_update = self.summary_update(summary_text, &fold);

        let candidate =
            self.commit_candidate(&labels, reading, &fold, commit.clone(), summary_update);
        let preconditions = MemoryCommitPreconditions {
            conversation_id: labels.conversation_id.to_string(),
            expected_transcript_revision: reading.snapshot.transcript_revision,
            expected_memory_revision: reading.snapshot.state.memory_revision,
            operation_id: labels.operation_id.to_string(),
        };
        let committed = self.commit(&preconditions, &candidate).await?;
        Ok(report(&labels, reading, fold, tally, commit, committed))
    }

    /// The summary row written with the commit, when there is new text.
    fn summary_update(
        &self,
        summary_text: Option<String>,
        fold: &Fold<'_>,
    ) -> Option<SummaryUpdate> {
        match (summary_text, fold.display_boundary, &fold.summary) {
            (Some(text), Some(last), Some(summary)) => Some(SummaryUpdate {
                summary_text: text,
                up_to_message_id: last.id.clone(),
                original_message_count: fold.folded.len() as i64,
                original_tokens: fold
                    .folded
                    .iter()
                    .map(|message| (self.count_tokens)(&message.content) as i64)
                    .sum(),
                summary_tokens: summary.tokens as i64,
            }),
            _ => None,
        }
    }

    fn commit_candidate(
        &self,
        labels: &AttemptLabels<'_>,
        reading: &Reading,
        fold: &Fold<'_>,
        commit: MemoryCommit,
        summary: Option<SummaryUpdate>,
    ) -> MemoryCommitCandidate {
        MemoryCommitCandidate {
            commit,
            summary,
            source_message_ids: fold
                .refolded
                .iter()
                .chain(&fold.fresh)
                .map(|message| message.id.clone())
                .collect(),
            transcript_revision: reading.snapshot.transcript_revision,
            extractor_model_identity: Some(self.utility_llm.model_name().to_string()),
            extractor_prompt_version: Some(EXTRACTOR_PROMPT_VERSION.to_string()),
            validator_version: Some(validator_version()),
            operation: labels.operation.to_string(),
        }
    }

    /// Make the candidate durable, then tell whoever forwards new memory.
    async fn commit(
        &self,
        preconditions: &MemoryCommitPreconditions,
        candidate: &MemoryCommitCandidate,
    ) -> std::result::Result<CommittedMemorySnapshot, CompactionError> {
        let committed = PhaseTiming::timed(
            &preconditions.conversation_id,
            "commit",
            self.memory.commit_memory(preconditions, candidate),
        )
        .await
        .map_err(CompactionError::Commit)?;

        // Notify spoke memory-forwarding only after `commit_memory` has
        // committed and released its write transaction.
        if let Some(trigger) = &self.spoke_trigger {
            if !candidate.commit.inserts.is_empty() {
                let ids: Vec<String> = candidate
                    .commit
                    .inserts
                    .iter()
                    .map(|item| item.id.as_str().to_owned())
                    .collect();
                trigger.on_memory_items_committed(&ids).await;
            }
        }
        Ok(committed)
    }
}

/// Log the commit and build the run's outcome.
fn report(
    labels: &AttemptLabels<'_>,
    reading: &Reading,
    fold: Fold<'_>,
    tally: Tally,
    commit: MemoryCommit,
    committed: CommittedMemorySnapshot,
) -> CompactionOutcome {
    let source = &reading.source;
    // Retaining the recent tail is the design, not unfinished work. This run
    // is incomplete only when the work cap stopped the read short of the
    // transcript, a batch was rejected and the watermark stayed behind it,
    // or a fold still has source below the watermark left to read.
    let incomplete = !source.reached_end
        || tally.rejection.is_some()
        || tally.halt.is_some()
        || !source.refold.finished;
    log_committed(labels, reading, &fold, &tally, &committed, incomplete);

    CompactionOutcome {
        status: if incomplete {
            CompactionStatus::Partial
        } else {
            CompactionStatus::Committed
        },
        memory_revision: committed.memory_revision,
        transcript_revision: committed.transcript_revision,
        processed_through_sequence: committed.processed_through_sequence,
        boundary_message_id: fold.display_boundary.map(|message| message.id.clone()),
        active_mandatory_count: committed.active_mandatory_count,
        active_optional_count: committed.active_optional_count,
        // The summary in force after this run: the refolded one, or the
        // one it left as it was.
        summary: commit
            .summary
            .clone()
            .or_else(|| fold.previous_summary.map(str::to_owned)),
        summary_tokens: fold.summary.as_ref().map_or(0, |summary| summary.tokens),
        summary_regenerated: fold
            .summary
            .as_ref()
            .is_some_and(|summary| summary.regenerated),
        commit,
        source_messages_read: source.window.len(),
        segments_submitted: tally.segments_submitted,
        segments_rejected: tally.segments_rejected,
        rejection_code: tally
            .rejection
            .map(|error| error.code().to_string())
            .or_else(|| tally.halt.map(str::to_string)),
        extraction_calls: tally.extraction_calls,
        repaired_batches: tally.repaired_batches,
        review_calls: tally.review_calls,
        review_degraded: tally.review_degraded,
        conflicts_recorded: tally.conflicts_recorded,
        commit_conflict_retries: labels.commit_conflict_retries,
        resume_after_sequence: incomplete.then_some(tally.accepted_through),
        refold_pending: !source.refold.finished,
        was_already_committed: committed.was_already_committed,
    }
}

fn log_committed(
    labels: &AttemptLabels<'_>,
    reading: &Reading,
    fold: &Fold<'_>,
    tally: &Tally,
    committed: &CommittedMemorySnapshot,
    incomplete: bool,
) {
    info!(
        conversation_id = labels.conversation_id,
        operation = labels.operation,
        memory_revision = committed.memory_revision,
        processed_through = committed.processed_through_sequence,
        mandatory = committed.active_mandatory_count,
        conflicts = tally.conflicts_recorded,
        rejected_segments = tally.segments_rejected.len(),
        refolded = fold.refolded.len(),
        refold_finished = reading.source.refold.finished,
        summary_through = ?fold.display_boundary.map(|message| message.sequence),
        incomplete,
        "Conversation memory committed"
    );
}
