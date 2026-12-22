//! Whether the wiki and the web may be asked, now that the library search has
//! come to whatever it came to.
use super::*;

/// The gate on this turn's external lookups.
#[derive(Clone, Copy)]
pub(super) struct ExternalGate {
    pub(super) allowed: bool,
    /// Why a web search that runs is recorded as running.
    pub(super) reason: WebSearchReason,
}

impl TurnRetrieval<'_> {
    /// Decides the gate from the library's result and the turn's interpretation
    /// as they stand, and logs what that means for the planned searches.
    pub(super) fn external_gate(
        &self,
        plan: &RetrievalPlan,
        outcome: &RetrievalPipelineOutcome,
        library: LibraryResult,
    ) -> ExternalGate {
        let search_flags = self.search_flags;
        let conversation_id = self.turn.conversation_id;
        let should_use_external_as_fallback =
            should_use_external_as_fallback(search_flags, &outcome.interpretation);
        let kb_sufficient = outcome
            .sufficiency
            .as_ref()
            .map(|verdict| verdict.sufficient);
        // A web search the intent step guessed at answers to the vault's verdict as
        // well as to its emptiness: passages too weak to answer from send the turn
        // out, passages that answer keep it on the machine. Every other external
        // search keeps the gate it always had.
        let intent_fallback = search_flags.web_fallback.then(|| {
            intent_web_fallback(
                library.attempted,
                library.searched,
                library.has_results,
                kb_sufficient,
            )
        });
        let allow_external_lookup = match intent_fallback {
            Some(reason) => reason.is_some(),
            None => should_execute_external_lookup(
                should_use_external_as_fallback,
                library.attempted,
                library.has_results,
                library.low_confidence,
            ),
        };
        let web_reason = intent_fallback
            .flatten()
            .unwrap_or(WebSearchReason::Requested);
        if (plan.should_search_web || plan.should_search_wiki) && !allow_external_lookup {
            info!(
                conversation_id = conversation_id,
                kb_attempted = library.attempted,
                kb_has_results = library.has_results,
                kb_low_confidence = library.low_confidence,
                kb_sufficient = ?kb_sufficient,
                web_fallback = search_flags.web_fallback,
                "Skipping external search because KB is sufficient for this turn"
            );
        } else if search_flags.web_fallback {
            info!(
                conversation_id = conversation_id,
                kb_searched = library.searched,
                kb_has_results = library.has_results,
                kb_sufficient = ?kb_sufficient,
                reason = ?web_reason,
                "Searching the web as the intent fallback: the vault fell short"
            );
        }
        ExternalGate {
            allowed: allow_external_lookup,
            reason: web_reason,
        }
    }
}
