//! Where a run starts and what it reads: the window past the watermark, the
//! refold range below it, and which of that may be used.
use lattice_core::domain::conversation::memory::{
    MemorySnapshot, SourceMessage, SourceRole, SuppressedSpan,
};

use crate::features::conversation::memory::selection::select_boundary;
use crate::features::conversation::memory::{
    CompactionError, CompactionRequest, CompactionTrigger,
};

use super::super::{summary_resume_point, CompactionJob, FoldTarget, PhaseTiming, Refold};

/// Where a run starts and what it is to do, settled from the snapshot.
pub(super) struct RunStart {
    /// The stored ledger cannot be trusted, so nothing is carried over.
    pub(super) rebuild: bool,
    /// Extraction reads source after this sequence.
    pub(super) start_after: i64,
    /// A fold reads source after this sequence.
    pub(super) refold_after: i64,
    pub(super) target: FoldTarget,
    refold_through: Option<i64>,
    operation: &'static str,
}

impl RunStart {
    pub(super) fn of(snapshot: &MemorySnapshot, request: &CompactionRequest) -> Self {
        // An unsupported schema or an invalidating edit means the stored ledger
        // cannot be trusted, so this run rebuilds from sequence zero rather than
        // appending to state it cannot read (invariant 14).
        let rebuild = !snapshot.is_usable();
        let start_after = if rebuild {
            0
        } else {
            snapshot.state.processed_through_sequence
        };
        // Where the working summary ends, and what this run does with it. The
        // summary usually trails the watermark: extraction runs after every
        // answer, the summary moves only when a fold is asked for. A rebuild
        // starts both from nothing.
        let refold_after = if rebuild {
            start_after
        } else {
            summary_resume_point(snapshot, start_after)
        };
        let target = FoldTarget::for_run(request, refold_after);
        let refold_through = target.below_watermark(refold_after, start_after);
        let operation = match (rebuild, request.trigger) {
            (true, _) => "rebuild",
            (false, CompactionTrigger::Automatic) => "auto_compact",
            (false, CompactionTrigger::Manual) => "compact",
            (false, CompactionTrigger::Maintenance) => "consolidate",
        };
        Self {
            rebuild,
            start_after,
            refold_after,
            target,
            refold_through,
            operation,
        }
    }

    /// Nothing to extract and nothing to fold.
    pub(super) fn is_idle(&self, snapshot: &MemorySnapshot) -> bool {
        snapshot.latest_sequence <= self.start_after && self.refold_through.is_none()
    }

    /// The label recorded on the commit's event.
    pub(super) fn operation_label(&self, refold_only: bool) -> &'static str {
        if refold_only {
            "refold_summary"
        } else {
            self.operation
        }
    }
}

/// The messages a run read, and how far into them it goes.
pub(super) struct SourceRead {
    /// Source past the watermark, oldest first.
    pub(super) window: Vec<SourceMessage>,
    /// The window reaches the end of the transcript.
    pub(super) reached_end: bool,
    pub(super) refold: Refold,
    /// How many messages of `window` this run takes.
    boundary: Option<usize>,
}

impl SourceRead {
    /// The part of the window this run takes.
    pub(super) fn prefix(&self) -> &[SourceMessage] {
        match self.boundary {
            Some(prefix_len) => self.window.get(..prefix_len).unwrap_or(&self.window),
            None => &[],
        }
    }

    /// The sequence extraction may accept through, or `None` with nothing to
    /// extract or fold.
    pub(super) fn boundary_sequence(&self, start_after: i64) -> Option<i64> {
        self.prefix()
            .last()
            .map(|message| message.sequence)
            .or(self.refold.boundary().map(|_| start_after))
    }
}

/// Everything a run read before extracting, fixed from here to the commit.
pub(super) struct Reading {
    pub(super) snapshot: MemorySnapshot,
    pub(super) start: RunStart,
    pub(super) source: SourceRead,
    /// What may be extracted from.
    pub(super) eligible: Vec<SourceMessage>,
    /// Spans the user asked to forget.
    pub(super) suppressed: Vec<SuppressedSpan>,
}

impl CompactionJob {
    /// Read the refold range and then the window past the watermark, whichever
    /// the run has.
    pub(super) async fn read_source(
        &self,
        conversation_id: &str,
        request: &CompactionRequest,
        snapshot: &MemorySnapshot,
        start: &RunStart,
    ) -> std::result::Result<SourceRead, CompactionError> {
        let refold = match start.refold_through {
            Some(through) => {
                PhaseTiming::timed(
                    conversation_id,
                    "read_refold_window",
                    self.read_refold(conversation_id, start.refold_after, through, snapshot),
                )
                .await?
            }
            None => Refold::none(),
        };

        let (window, reached_end) = if snapshot.latest_sequence > start.start_after {
            PhaseTiming::timed(
                conversation_id,
                "read_source_window",
                self.read_window(conversation_id, start.start_after, snapshot.latest_sequence),
            )
            .await?
        } else {
            (Vec::new(), true)
        };
        let boundary = self.window_boundary(request, &window, reached_end);
        Ok(SourceRead {
            window,
            reached_end,
            refold,
            boundary,
        })
    }

    /// How many messages of `window` to take, or `None` for none.
    fn window_boundary(
        &self,
        request: &CompactionRequest,
        window: &[SourceMessage],
        reached_end: bool,
    ) -> Option<usize> {
        let keep_recent = request
            .keep_recent_messages
            .unwrap_or(self.config.keep_recent_messages)
            .max(1);
        if request.trigger == CompactionTrigger::Maintenance {
            // Only completed turns: never extract a pending user turn while its
            // answer is being generated. Recent messages remain available raw.
            window
                .iter()
                .rposition(|m| m.role == SourceRole::Assistant && m.status == "completed")
                .map(|index| index + 1)
        } else {
            select_boundary(window, reached_end, keep_recent)
        }
    }

    /// Settle what of the source may be used: which messages are eligible, and
    /// what the user has since forgotten.
    pub(super) async fn screen_source(
        &self,
        conversation_id: &str,
        snapshot: MemorySnapshot,
        start: RunStart,
        source: SourceRead,
    ) -> std::result::Result<Reading, CompactionError> {
        // A failed assistant output is not shown at all. It cannot be evidence
        // (§6.2 rule 8), and offering it as context invites a quote that the
        // validator would then reject, taking the whole batch with it. The
        // watermark still covers it: it was considered, not skipped.
        let eligible: Vec<SourceMessage> = source
            .prefix()
            .iter()
            .filter(|message| message.is_eligible_source())
            .cloned()
            .collect();
        // The user's forgets, read once for everything this attempt may extract
        // from or fold: a rebuild extracts from the original messages again,
        // and every fold is made from them.
        let suppressed = PhaseTiming::timed(
            conversation_id,
            "read_suppressions",
            self.suppressed_spans(conversation_id, eligible.iter().chain(&source.refold.read)),
        )
        .await?;
        Ok(Reading {
            snapshot,
            start,
            source,
            eligible,
            suppressed,
        })
    }
}
