//! The wiki/web phase as the pipeline drives it: what it works from, whether it
//! runs beside the library search or after it, and how what it found joins the
//! turn. What the phase itself does is in `external_lookup` and `web_pages`.
use super::*;
use crate::features::conversation::chat::turn_record::TurnRecorder;
use std::future::Future;

pub(super) struct ExternalLookup<'a> {
    pub(super) container: &'a dyn ChatRuntime,
    /// The turn's stop button, resolved once from the runtime above.
    pub(super) cancellation:
        &'a crate::features::conversation::chat::cancellation::TurnCancellationRegistry,
    pub(super) conv_service: &'a Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    pub(super) conversation_id: &'a str,
    pub(super) request_id: &'a str,
    pub(super) validated_message: &'a str,
    /// The model answering the turn, which stands in when no utility model
    /// loads.
    chat_llm: &'a Arc<dyn lattice_core::application::ports::LLMPort>,
    pub(super) search_flags: SearchFlags,
    pub(super) highlight_terms: &'a [String],
    pub(super) excerpt_chars: usize,
    pub(super) tuning: &'a RetrievalTuningSettingsDto,
    /// Characters of fetched page text this turn's prompt has room for.
    pub(super) page_budget_chars: usize,
    pub(super) wiki_planned: bool,
    pub(super) web_planned: bool,
    /// What this turn's attached files are about, when it has any. The web
    /// query is rewritten from the reader's words, and a message that only
    /// points at an attachment ("reference this chat I attached") carries no
    /// subject of its own.
    pub(super) attachment_digest: Option<&'a str>,
    /// Highlighted passage when this turn belongs to a message tangent.
    pub(super) tangent_focus: Option<&'a TangentFocus>,
    /// Every lookup below says what it is doing and what came of it.
    pub(super) recorder: &'a TurnRecorder,
}

/// What the wiki/web phase produced, merged into the outcome by the caller.
pub(super) struct ExternalPhaseOutcome {
    /// The utility model's reading of the turn. `None` when it was not
    /// requested or failed.
    pub(super) interpretation: Option<HyDEInterpretation>,
    /// Wall-clock of query preparation, during which the interpretation and
    /// the web-query rewrite run concurrently.
    pub(super) query_prep_ms: u64,
    pub(super) wiki: Option<ExternalSearchResult>,
    pub(super) web: Option<ExternalSearchResult>,
}

/// Which lookups a turn runs, settled before any of them starts.
#[derive(Clone, Copy)]
pub(super) struct Lookups {
    pub(super) run_kb: bool,
    pub(super) external_planned: bool,
    pub(super) kb_alongside_external: bool,
}

impl Lookups {
    /// Whether a wiki/web phase that has not run yet still should, now that the
    /// library search and the gate have had their say.
    pub(super) fn still_owes_external(
        self,
        outcome: &RetrievalPipelineOutcome,
        allow_external_lookup: bool,
    ) -> bool {
        outcome.short_circuit_response.is_none() && self.external_planned && allow_external_lookup
    }
}

impl TurnRetrieval<'_> {
    /// The wiki/web phase this turn would run. `evidence_left` sizes the pages
    /// it reads.
    pub(super) fn external_lookup(
        &self,
        plan: &RetrievalPlan,
        evidence_left: EvidenceBudget,
    ) -> ExternalLookup<'_> {
        ExternalLookup {
            container: self.container,
            cancellation: &self.cancellation,
            conv_service: self.turn.conv_service,
            conversation_id: self.turn.conversation_id,
            request_id: self.turn.request_id,
            validated_message: self.turn.message,
            chat_llm: self.turn.llm,
            search_flags: self.search_flags,
            highlight_terms: self.turn.highlight_terms,
            excerpt_chars: self.settings.llm.tool_output.excerpt_chars as usize,
            tuning: &self.settings.search.retrieval_tuning,
            page_budget_chars: super::super::page_budget::page_budget_chars(&evidence_left),
            wiki_planned: plan.should_search_wiki,
            web_planned: plan.should_search_web,
            attachment_digest: self.attachment_digest,
            tangent_focus: self.turn.tangent_focus,
            recorder: self.turn.recorder,
        }
    }

    /// Merges what the wiki/web phase found into the outcome, if it ran.
    pub(super) fn merge_external(
        &self,
        outcome: &mut RetrievalPipelineOutcome,
        external_phase: Option<ExternalPhaseOutcome>,
        allow_external_lookup: bool,
    ) {
        let Some(phase) = external_phase else {
            return;
        };
        let conversation_id = self.turn.conversation_id;
        outcome.sub_timings.external_hyde_interpretation_ms = phase.query_prep_ms;
        // The utility model's interpretation replaces KB's unless KB produced
        // HyDE text of its own, which is when the sequential order skipped the
        // external interpretation. KB retrieval never does today, so both
        // orders hand chat the external interpretation whenever it succeeded.
        if outcome.interpretation.hyde_text.is_none() {
            if let Some(interpretation) = phase.interpretation {
                outcome.interpretation = interpretation;
            }
        }
        // Rechecked because a concurrent phase started before KB's
        // interpretation existed. Wiki before web whatever finished first, so
        // the merged sources and context match the sequential order.
        let fetched_anything = phase.wiki.is_some() || phase.web.is_some();
        debug_assert!(
            allow_external_lookup || !fetched_anything,
            "a concurrent external phase fetched results the gate then closed on"
        );
        if !allow_external_lookup && fetched_anything {
            warn!(
                conversation_id = conversation_id,
                "Discarding external results the gate closed on after they were fetched"
            );
        }
        // The short-circuit answer is the whole turn: merging searches onto it
        // would cite sources the reply never used.
        if allow_external_lookup && outcome.short_circuit_response.is_none() {
            if let Some(wiki) = phase.wiki {
                attach_wiki_results(outcome, wiki);
            }
            if let Some(web) = phase.web {
                attach_web_results(outcome, web);
            }
        }
    }
}

impl ExternalLookup<'_> {
    /// Which lookups the turn runs, from its plan and whether it has already
    /// been answered.
    pub(super) fn lookups(
        &self,
        plan: &RetrievalPlan,
        outcome: &RetrievalPipelineOutcome,
    ) -> Lookups {
        let run_kb = outcome.short_circuit_response.is_none() && plan.should_search_kb;
        let external_planned = outcome.short_circuit_response.is_none() && self.is_planned();
        // KB and the external phase overlap only when no KB result can close the
        // external-lookup gate. The low-confidence clarify in `take_in_library`
        // needs no wiki or web search planned, so it never applies to a turn that
        // takes this path. A web search the intent step guessed at never takes
        // it: the vault is searched first and decides whether the web is asked
        // at all.
        let kb_alongside_external =
            run_kb && external_planned && kb_can_run_alongside_external(self.search_flags);
        Lookups {
            run_kb,
            external_planned,
            kb_alongside_external,
        }
    }

    /// Runs the library search, with this phase beside it when the two may
    /// overlap. The phase comes back `None` when it has not run: the two did not
    /// overlap, or the turn was stopped while the utility model loaded.
    pub(super) async fn run_with_library<S: Future>(
        &self,
        lookups: Lookups,
        library_search: S,
        interpretation: &HyDEInterpretation,
    ) -> (Option<S::Output>, Option<ExternalPhaseOutcome>) {
        if lookups.kb_alongside_external {
            // The external phase interprets the turn itself instead of waiting on
            // KB's interpretation, so it starts from the raw message. It searches on
            // the promise of `kb_can_run_alongside_external`: no KB result can close
            // the gate on a turn that takes this path. The merge in
            // `merge_external` re-checks the gate and complains if that promise
            // ever breaks.
            let external_future =
                self.run_unless_stopped(interpretation, WebSearchReason::Requested);
            let (kb_result, phase) = tokio::join!(library_search, external_future);
            (Some(kb_result), phase)
        } else if lookups.run_kb {
            (Some(library_search.await), None)
        } else {
            (None, None)
        }
    }

    /// Loads the utility model and runs the phase, starting from
    /// `base_interpretation`. `None` when the turn was stopped while the model
    /// loaded, before anything was asked.
    pub(super) async fn run_unless_stopped(
        &self,
        base_interpretation: &HyDEInterpretation,
        web_reason: WebSearchReason,
    ) -> Option<ExternalPhaseOutcome> {
        let utility_llm = resolve_external_utility_llm(self.container, self.chat_llm).await;
        if self.cancellation.is_cancel_requested(self.request_id) {
            return None;
        }
        let interpret = base_interpretation.hyde_text.is_none();
        Some(
            self.run(&utility_llm, base_interpretation, interpret, web_reason)
                .await,
        )
    }
}

async fn resolve_external_utility_llm(
    container: &dyn ChatRuntime,
    chat_llm: &Arc<dyn lattice_core::application::ports::LLMPort>,
) -> Arc<dyn lattice_core::application::ports::LLMPort> {
    match (container.utility_llm_loader())().await {
        Ok(Some(util)) => {
            tracing::debug!("Using configured utility LLM for HyDE/query-rewrite");
            util
        }
        Ok(None) => {
            tracing::debug!(
                "No utility LLM configured — external search rewriting may use the chat LLM \
                 (set one in Settings → Models & AI → Models & Roles to speed up retrieval)"
            );
            Arc::clone(chat_llm)
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                "Utility LLM load failed — external search rewriting may use the chat LLM"
            );
            Arc::clone(chat_llm)
        }
    }
}
