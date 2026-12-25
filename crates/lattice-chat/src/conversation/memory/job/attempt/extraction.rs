//! The batch loop: each batch is extracted, reviewed and applied to the
//! ledger, until one cannot be accepted.
use std::collections::VecDeque;
use std::ops::ControlFlow;

use tracing::info;

use lattice_core::application::ports::llm_port::chars_within_tokens;
use lattice_core::domain::conversation::memory::{
    apply_patch, drop_forgotten_additions, MemoryKind, MemoryValidationError, SemanticVerdict,
    SourceMessage, SuppressedSpan, ValidatedPatch,
};

use crate::conversation::memory::extract::{self, ExtractionOutcome};
use crate::conversation::memory::prompts::ContextPassage;
use crate::conversation::memory::segment::{self, SourceSegment};
use crate::conversation::memory::selection::{adjacent_context, quotable_messages, render_context};
use crate::conversation::memory::verify::{self, VerificationOutcome};
use crate::conversation::memory::{CompactionError, Deadline};

use super::super::{hold_before, CandidateLedger, CompactionJob, PhaseTiming};
use super::source::Reading;

/// The batch loop's running state.
pub(super) struct Extraction {
    /// What the run has decided to commit.
    pub(super) ledger: CandidateLedger,
    pub(super) tally: Tally,
}

/// What the loop accepted, refused and spent.
pub(super) struct Tally {
    /// How far the watermark may advance.
    pub(super) accepted_through: i64,
    pub(super) segments_submitted: usize,
    pub(super) segments_rejected: Vec<String>,
    pub(super) rejection: Option<MemoryValidationError>,
    pub(super) halt: Option<&'static str>,
    pub(super) extraction_calls: usize,
    pub(super) repaired_batches: usize,
    pub(super) review_calls: usize,
    pub(super) review_degraded: bool,
    pub(super) conflicts_recorded: usize,
}

impl Tally {
    fn new(accepted_through: i64, segments_submitted: usize) -> Self {
        Self {
            accepted_through,
            segments_submitted,
            segments_rejected: Vec::new(),
            rejection: None,
            halt: None,
            extraction_calls: 0,
            repaired_batches: 0,
            review_calls: 0,
            review_degraded: false,
            conflicts_recorded: 0,
        }
    }

    /// Leave `batch` and everything after it unprocessed.
    fn hold(&mut self, start_after: i64, batch: &[SourceSegment]) {
        self.segments_rejected.extend(extract::segment_ids(batch));
        self.accepted_through = hold_before(batch, start_after, self.accepted_through);
    }
}

/// What every batch of a run is read against.
struct BatchInputs<'a> {
    job: &'a CompactionJob,
    conversation_id: &'a str,
    deadline: &'a Deadline,
    eligible: &'a [SourceMessage],
    suppressed: &'a [SuppressedSpan],
    start_after: i64,
    next_revision: i64,
}

impl CompactionJob {
    /// Segment the eligible source and take it batch by batch.
    pub(super) async fn extract_batches(
        &self,
        conversation_id: &str,
        deadline: &Deadline,
        reading: &Reading,
        boundary_sequence: i64,
    ) -> std::result::Result<Extraction, CompactionError> {
        let eligible = &reading.eligible;
        let segments = segment::segment_messages(
            eligible,
            self.config.segment_max_bytes,
            self.config.segment_overlap_chars,
        );
        let segments_submitted = segments.len();
        let batches = segment::plan_batches(
            segments,
            self.config.max_segments_per_batch,
            self.config.max_batch_bytes,
        );

        let ledger = CandidateLedger::new(
            reading
                .snapshot
                .active_items
                .iter()
                .cloned()
                .chain(self.shared_items(conversation_id, eligible).await)
                .collect(),
        );
        let inputs = BatchInputs {
            job: self,
            conversation_id,
            deadline,
            eligible,
            suppressed: &reading.suppressed,
            start_after: reading.start.start_after,
            next_revision: reading.snapshot.state.memory_revision + 1,
        };
        let mut extraction = Extraction {
            ledger,
            tally: Tally::new(boundary_sequence, segments_submitted),
        };
        let mut waiting = VecDeque::from(batches);
        while let Some(batch) = waiting.pop_front() {
            if let Some((first, rest)) = extraction.divided(&inputs, &batch) {
                // A lone segment cut in two is one more than was planned.
                extraction.tally.segments_submitted += first.len() + rest.len() - batch.len();
                waiting.push_front(rest);
                waiting.push_front(first);
                continue;
            }
            if extraction.batch(&inputs, &batch).await?.is_break() {
                break;
            }
        }
        Ok(extraction)
    }
}

impl Extraction {
    /// `batch` as two when the model's window does not hold it. `None` when it
    /// does, or when the window has no room beside the memories already held,
    /// which no smaller batch changes.
    fn divided(
        &self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
    ) -> Option<(Vec<SourceSegment>, Vec<SourceSegment>)> {
        if self.room_beside(inputs, batch, &[]) > 0 || self.room_beside(inputs, &[], &[]) == 0 {
            return None;
        }
        segment::halves(batch, inputs.job.config.segment_overlap_chars)
    }

    fn room_beside(
        &self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
        context: &[ContextPassage<'_>],
    ) -> usize {
        let llm = inputs.job.utility_llm.as_ref();
        extract::room_beside(llm, batch, context, self.ledger.active())
    }

    /// `context` cut to what the window holds beside `batch`, shared evenly;
    /// none of it when no share fits.
    fn context_beside<'a>(
        &self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
        context: &[&'a SourceMessage],
    ) -> Vec<ContextPassage<'a>> {
        let room = self.room_beside(inputs, batch, &[]);
        let chars_per_token = inputs.job.utility_llm.chars_per_token();
        let mut share = chars_within_tokens(room, chars_per_token) / context.len().max(1);
        // The share is of plain text; labels and escapes come on top.
        while share > 0 {
            let shown = render_context(context, share);
            if self.room_beside(inputs, batch, &shown) > 0 {
                return shown;
            }
            share /= 2;
        }
        Vec::new()
    }

    /// One batch. `Break` leaves it and every later batch unprocessed.
    async fn batch(
        &mut self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
    ) -> std::result::Result<ControlFlow<()>, CompactionError> {
        let Some(mut outcome) = self.extract(inputs, batch).await? else {
            return Ok(ControlFlow::Break(()));
        };
        let forgotten = drop_forgotten_additions(&mut outcome.patch, inputs.suppressed);
        if forgotten > 0 {
            info!(
                conversation_id = inputs.conversation_id,
                forgotten, "Dropped extracted memory that quotes forgotten text"
            );
        }
        let review = self.review(inputs, &outcome.patch).await?;
        Ok(self.apply(inputs, batch, &outcome.patch, &review))
    }

    /// Ask the model for the batch's patch; `None` when it was rejected.
    async fn extract(
        &mut self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
    ) -> std::result::Result<Option<ExtractionOutcome>, CompactionError> {
        let llm = inputs.job.utility_llm.as_ref();
        let context = adjacent_context(inputs.eligible, batch);
        let quotable = quotable_messages(inputs.eligible, batch, &context);
        let rendered = self.context_beside(inputs, batch, &context);

        let outcome = PhaseTiming::timed(
            inputs.conversation_id,
            "extract",
            extract::extract_segments(
                llm,
                inputs.deadline,
                batch,
                &quotable,
                &rendered,
                self.ledger.active(),
            ),
        )
        .await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(CompactionError::Rejected(error)) => {
                // Everything from this batch onward stays unprocessed, so
                // the same source is offered again next time (§6.2).
                self.tally.hold(inputs.start_after, batch);
                self.tally.rejection = Some(error);
                return Ok(None);
            }
            Err(other) => return Err(other),
        };
        self.tally.extraction_calls += outcome.attempts;
        if outcome.repaired {
            self.tally.repaired_batches += 1;
        }
        Ok(Some(outcome))
    }

    /// Resolve the evidence the patch cites and have the patch reviewed.
    async fn review(
        &mut self,
        inputs: &BatchInputs<'_>,
        patch: &ValidatedPatch,
    ) -> std::result::Result<VerificationOutcome, CompactionError> {
        let evidence = PhaseTiming::timed(
            inputs.conversation_id,
            "resolve_review_evidence",
            inputs.job.resolve_review_evidence(
                inputs.conversation_id,
                patch,
                inputs.eligible,
                self.ledger.active(),
            ),
        )
        .await?;
        let review = PhaseTiming::timed(
            inputs.conversation_id,
            "review",
            verify::review_patch(
                inputs.job.utility_llm.as_ref(),
                inputs.deadline,
                patch,
                self.ledger.active(),
                inputs.eligible,
                &evidence,
            ),
        )
        .await?;
        self.tally.review_calls += review.calls;
        self.tally.review_degraded |= review.degraded;
        Ok(review)
    }

    /// Apply the reviewed patch to the ledger, unless an optional addition is
    /// still in doubt.
    fn apply(
        &mut self,
        inputs: &BatchInputs<'_>,
        batch: &[SourceSegment],
        patch: &ValidatedPatch,
        review: &VerificationOutcome,
    ) -> ControlFlow<()> {
        // §6.3: confidently unsupported operations are filtered by
        // `apply_patch`. They must not poison supported operations from the
        // same batch or stall the watermark forever when an extractor keeps
        // proposing the same assistant-derived detail. The source is still
        // covered by the working summary. An *ambiguous* optional addition
        // remains different: dropping it after a reviewer outage or genuine
        // uncertainty could silently lose user memory, so that case retries.
        if patch.additions.iter().any(|addition| {
            !addition.kind.is_mandatory()
                && !matches!(
                    review.addition_verdicts.get(&addition.candidate_id),
                    Some(SemanticVerdict::Supported | SemanticVerdict::Unsupported)
                )
        }) {
            self.tally.hold(inputs.start_after, batch);
            self.tally.halt = Some("ambiguous_optional_addition");
            return ControlFlow::Break(());
        }
        let commit = apply_patch(
            inputs.conversation_id,
            patch,
            self.ledger.active(),
            &review.addition_verdicts,
            &review.transition_verdicts,
            inputs.next_revision,
            self.tally.accepted_through,
        );
        self.tally.conflicts_recorded += commit
            .inserts
            .iter()
            .filter(|item| item.kind == MemoryKind::UnresolvedChange)
            .count();
        self.ledger.absorb(commit);
        ControlFlow::Continue(())
    }
}
