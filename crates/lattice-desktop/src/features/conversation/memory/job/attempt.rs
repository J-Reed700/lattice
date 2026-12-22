//! The body of one compaction attempt.
use lattice_core::domain::conversation::memory::MemorySnapshot;

use super::super::{CompactionError, CompactionOutcome, CompactionRequest, Deadline};
use super::{CompactionJob, PhaseTiming};

mod extraction;
mod fold;
mod publish;
mod source;

use extraction::Tally;
use publish::AttemptLabels;
use source::RunStart;

impl CompactionJob {
    /// One whole attempt, from snapshot to commit.
    pub(super) async fn attempt(
        &self,
        conversation_id: &str,
        request: &CompactionRequest,
        operation_id: &str,
        deadline: &Deadline,
        commit_conflict_retries: usize,
    ) -> std::result::Result<CompactionOutcome, CompactionError> {
        deadline.check()?;
        let snapshot = PhaseTiming::timed(
            conversation_id,
            "load_snapshot",
            self.memory.load_snapshot(conversation_id),
        )
        .await?;

        let start = RunStart::of(&snapshot, request);
        if start.is_idle(&snapshot) {
            return Ok(CompactionOutcome::nothing(&snapshot));
        }
        let source = self
            .read_source(conversation_id, request, &snapshot, &start)
            .await?;
        let Some(boundary_sequence) = source.boundary_sequence(start.start_after) else {
            return Ok(CompactionOutcome::nothing(&snapshot));
        };
        let reading = self
            .screen_source(conversation_id, snapshot, start, source)
            .await?;

        let extraction = self
            .extract_batches(conversation_id, deadline, &reading, boundary_sequence)
            .await?;
        // Nothing was accepted: there is no watermark to advance, and unless
        // source below it is being folded there is no summary worth writing,
        // so this attempt commits nothing at all. A refold does not wait on
        // extraction: it reads only source the ledger already covers.
        let refold_only = extraction.tally.accepted_through <= reading.start.start_after;
        if refold_only && reading.source.refold.boundary().is_none() {
            return uncommitted(extraction.tally, &reading.snapshot);
        }

        let fold = self
            .fold(
                conversation_id,
                deadline,
                &reading,
                &extraction,
                refold_only,
            )
            .await?;
        let labels = AttemptLabels {
            conversation_id,
            operation_id,
            operation: reading.start.operation_label(refold_only),
            commit_conflict_retries,
        };
        self.publish(labels, &reading, extraction, fold).await
    }
}

/// The result of a run with nothing to commit: an error if a batch stopped it.
fn uncommitted(
    tally: Tally,
    snapshot: &MemorySnapshot,
) -> std::result::Result<CompactionOutcome, CompactionError> {
    if let Some(error) = tally.rejection {
        return Err(CompactionError::Rejected(error));
    }
    if let Some(code) = tally.halt {
        return Err(CompactionError::ReviewUnresolved(code));
    }
    Ok(CompactionOutcome::nothing(snapshot))
}
