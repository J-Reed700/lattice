//! What a run folds into the working summary, where the display boundary
//! lands, and the summary itself.
use lattice_core::domain::conversation::memory::SourceMessage;

use crate::features::conversation::memory::summarize::{self, FittedSummary};
use crate::features::conversation::memory::{CompactionError, Deadline};

use super::super::{redact_forgotten, CandidateLedger, CompactionJob, PhaseTiming};
use super::extraction::Extraction;
use super::source::{Reading, SourceRead};

/// What a run processed, and where that leaves the working summary.
pub(super) struct Fold<'a> {
    /// Source extraction accepted this run.
    pub(super) fresh: Vec<SourceMessage>,
    /// Eligible source read back from below the watermark.
    pub(super) refolded: Vec<SourceMessage>,
    /// What the summariser is handed.
    pub(super) folded: Vec<SourceMessage>,
    /// The message the summary ends on, when this run folds one.
    pub(super) display_boundary: Option<&'a SourceMessage>,
    /// The summary the run started from; none on a rebuild.
    pub(super) previous_summary: Option<&'a str>,
    /// The new summary, when one was written.
    pub(super) summary: Option<FittedSummary>,
}

/// What the summariser is given.
struct SummaryInputs<'a> {
    previous_summary: Option<&'a str>,
    folded: &'a [SourceMessage],
    ledger: &'a CandidateLedger,
    forgotten_labels: &'a [String],
}

impl CompactionJob {
    /// Choose what to fold, and fold it into a new working summary.
    pub(super) async fn fold<'a>(
        &self,
        conversation_id: &str,
        deadline: &Deadline,
        reading: &'a Reading,
        extraction: &Extraction,
        refold_only: bool,
    ) -> std::result::Result<Fold<'a>, CompactionError> {
        let accepted_through = extraction.tally.accepted_through;
        // What this run processed, recorded on the commit's event.
        let fresh: Vec<SourceMessage> = reading
            .eligible
            .iter()
            .filter(|message| message.sequence <= accepted_through)
            .cloned()
            .collect();
        let refold = &reading.source.refold;
        let refolded = refold.eligible();
        // Where the summary ends after this run, or `None` to leave it.
        let fold_end = reading
            .start
            .target
            .end(reading.start.refold_after, accepted_through);
        let folded = folded_source(&refolded, &fresh, fold_end, refold.finished);
        // The one place source text enters the summariser, for a normal fold,
        // a refold and a rebuild alike, so this is where a user's forget is
        // enforced: the summary is rebuilt from the originals, and the
        // forgotten value must not come back with it. Forgotten spans are cut
        // out; the forgotten facts are named, so a restatement elsewhere is
        // left out as well.
        let folded = redact_forgotten(folded, &reading.suppressed);
        let forgotten_labels = self.labels_to_leave_out(conversation_id, &folded).await?;
        let display_boundary = display_boundary(&reading.source, fold_end);
        // A rebuild must not fold an earlier summary back in: that summary was
        // written against a boundary this run is discarding (§7.2).
        let previous_summary = if reading.start.rebuild {
            None
        } else {
            reading.snapshot.summary.as_deref()
        };
        let summary = match display_boundary {
            Some(_) => {
                let inputs = SummaryInputs {
                    previous_summary,
                    folded: &folded,
                    ledger: &extraction.ledger,
                    forgotten_labels: &forgotten_labels,
                };
                self.folded_summary(conversation_id, deadline, inputs, refold_only)
                    .await?
            }
            None => None,
        };
        Ok(Fold {
            fresh,
            refolded,
            folded,
            display_boundary,
            previous_summary,
            summary,
        })
    }

    /// The forgotten facts to name to the summariser. With nothing to fold
    /// there is nothing to read.
    async fn labels_to_leave_out(
        &self,
        conversation_id: &str,
        folded: &[SourceMessage],
    ) -> std::result::Result<Vec<String>, CompactionError> {
        if folded.is_empty() {
            return Ok(Vec::new());
        }
        Ok(PhaseTiming::timed(
            conversation_id,
            "read_forgotten_labels",
            self.memory.forgotten_labels(conversation_id),
        )
        .await?)
    }

    /// The new summary, or `None` when it cannot be folded and the extraction
    /// can commit without it.
    async fn folded_summary(
        &self,
        conversation_id: &str,
        deadline: &Deadline,
        inputs: SummaryInputs<'_>,
        refold_only: bool,
    ) -> std::result::Result<Option<FittedSummary>, CompactionError> {
        let summary = PhaseTiming::timed(
            conversation_id,
            "summary",
            summarize::fold_summary(
                self.utility_llm.as_ref(),
                deadline,
                inputs.previous_summary,
                inputs.folded,
                &inputs.ledger.mandatory_labels(conversation_id),
                inputs.forgotten_labels,
                self.config.summary_token_budget,
                self.count_tokens.as_ref(),
            ),
        )
        .await;
        match summary {
            Ok(summary) => Ok(Some(summary)),
            // What extraction accepted does not depend on the
            // summary: a fold that does not fit or comes back
            // empty would do so every time, so the accepted batches
            // commit and the summary stays as it was.
            Err(
                error @ (CompactionError::SummaryTooLarge { .. } | CompactionError::SummaryEmpty),
            ) if !refold_only => {
                tracing::warn!(
                    conversation_id,
                    %error,
                    "The working summary could not be folded; committing the extraction with the summary unchanged"
                );
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

/// Only eligible text is folded: a failed assistant output is not part
/// of the conversation's progress. Refolded source goes first, in
/// conversation order. Fresh source joins it only once the refold has
/// reached its end: the summary's boundary is where the next fold
/// resumes, so nothing may sit unfolded behind it. Fresh source
/// extracted meanwhile is folded later, as part of the range the next
/// fold covers.
fn folded_source(
    refolded: &[SourceMessage],
    fresh: &[SourceMessage],
    fold_end: Option<i64>,
    refold_finished: bool,
) -> Vec<SourceMessage> {
    match fold_end {
        None => Vec::new(),
        Some(end) if refold_finished => refolded
            .iter()
            .chain(fresh.iter().filter(|message| message.sequence <= end))
            .cloned()
            .collect(),
        Some(_) => refolded.to_vec(),
    }
}

/// The *display* boundary points at the last message folded over,
/// eligible or not, because that is where the summary ends and where
/// the divider belongs.
fn display_boundary(source: &SourceRead, fold_end: Option<i64>) -> Option<&SourceMessage> {
    let refold_boundary = source.refold.boundary();
    match fold_end {
        None => None,
        Some(end) if source.refold.finished => source
            .prefix()
            .iter()
            .rev()
            .find(|message| message.sequence <= end)
            .or(refold_boundary),
        Some(_) => refold_boundary,
    }
}
