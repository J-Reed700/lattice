//! The library's side of a turn: the document a follow-up points back to, the
//! knowledge-base search, and taking in what that search found.
use super::*;
use lattice_core::application::services::context_assembler::EvidenceShare;

impl TurnRetrieval<'_> {
    /// Reads the last document when that is the route, and searches the library
    /// instead when there turns out to be none to read. Returns what is left of
    /// the evidence budget for passages and pages.
    pub(super) async fn read_followup(
        &self,
        plan: &mut RetrievalPlan,
        outcome: &mut RetrievalPipelineOutcome,
    ) -> EvidenceBudget {
        let evidence = outcome.evidence;
        let llm = self.turn.llm;
        if outcome.short_circuit_response.is_none()
            && plan.route_action == RouterAction::UseLastDocument
        {
            outcome.followup_context = build_followup_context(
                self.container,
                self.turn.conv_service,
                self.turn.conversation_id,
                self.conversation_document_context,
                self.turn.highlight_terms,
                // The document under discussion, like an attachment, outranks
                // what a search turns up but must leave room to search and cite.
                evidence.allowance(EvidenceShare::ATTACHMENTS),
                llm,
                self.settings.llm.tool_output.excerpt_chars as usize,
                self.turn.tangent_focus,
            )
            .await;
        }
        if outcome.short_circuit_response.is_none()
            && plan.route_action == RouterAction::UseLastDocument
            && outcome.followup_context.is_none()
            && !self.search_flags.skip_auto_kb
            && self.router_decision.router_may_search
        {
            plan.should_search_kb = true;
        }
        // The follow-up document is charged before the passages and pages are sized
        // from what is left.
        let mut evidence = evidence;
        if let Some((document, _)) = &outcome.followup_context {
            evidence.charge(llm.count_tokens(&document.render_for_count()));
        }
        evidence
    }

    /// The knowledge-base search and how long it took. Nothing runs, and no
    /// time is counted, until the future is first polled.
    pub(super) async fn library_search(&self, evidence_tokens: usize) -> (KbRetrievalOutcome, u64) {
        let kb_retrieval_start = Instant::now();
        let kb_outcome = run_kb_retrieval(
            self.container,
            self.turn,
            self.search_flags,
            evidence_tokens,
            self.turn.llm.chars_per_token(),
            &self.settings.search.retrieval_tuning,
            &self.cancellation.turn_token(self.turn.request_id),
            self.scope_snapshot,
        )
        .await;
        (kb_outcome, elapsed_ms(kb_retrieval_start))
    }

    /// Moves what the library search found into the outcome, and answers a
    /// strict turn that found too little with a clarifying question.
    pub(super) fn take_in_library(
        &self,
        plan: &RetrievalPlan,
        outcome: &mut RetrievalPipelineOutcome,
        searched: Option<(KbRetrievalOutcome, u64)>,
    ) -> LibraryResult {
        let Some((kb_outcome, kb_total_ms)) = searched else {
            return LibraryResult::NOT_SEARCHED;
        };
        let router_settings = &self.settings.llm.router;
        outcome.kb_attempted = true;
        outcome.interpretation = kb_outcome.interpretation;
        outcome.search_response = kb_outcome.search_response;
        outcome.sources = kb_outcome.sources;
        outcome.kb_unavailable_reason = kb_outcome.kb_unavailable_reason;
        outcome.sub_timings = kb_outcome.timings;
        outcome.searched_documents = kb_outcome.searched_documents;
        outcome.scope_is_linked = kb_outcome.scope_is_linked;
        outcome.sufficiency = kb_outcome.sufficiency;
        outcome.sub_timings.kb_total_ms = kb_total_ms;
        let library = LibraryResult {
            attempted: true,
            searched: kb_outcome.searched,
            has_results: !outcome.search_response.results.is_empty(),
            low_confidence: kb_outcome.low_confidence,
        };

        if router_settings.enabled
            && self.search_flags.strict_sources
            && kb_outcome.low_confidence
            && !plan.should_search_web
            && !plan.should_search_wiki
            && outcome.short_circuit_response.is_none()
            // With the recent document read, there is nothing to ask about it.
            && outcome.followup_context.is_none()
            && self.router_decision.recent_doc_meta.is_some()
        {
            outcome.short_circuit_response = Some(build_router_clarify_response(
                router_settings,
                &self.router_decision.recent_doc_meta,
                self.turn.message,
                None,
            ));
            outcome.search_response = empty_search_response();
            outcome.sources.clear();
            info!(
                conversation_id = self.turn.conversation_id,
                "Low-confidence retrieval triggered clarify fallback"
            );
        }
        library
    }
}
