//! The turn's first plan: which way it is chosen, what is searched besides,
//! and the planner calls, whose opening half a retry shares.

use std::sync::Arc;
use std::time::Instant;

use tracing::{info, warn};

use crate::features::conversation::chat::ports::TangentFocus;
use crate::features::conversation::chat::turn_record::TurnStepKind;
use crate::features::conversation::chat::ChatTurn;
use crate::features::conversation::ConversationServiceTrait;
use lattice_core::application::contracts::search::CorpusDocument;
use lattice_core::application::ports::LLMPort;

use super::super::corpus_plan::{self, CorpusSearchPlan, PlannerTurn};
use super::super::{
    build_hyde_context_window_for_conversation, elapsed_ms, load_followup_turn_anchor_terms,
    select_informative_terms, tokenize_keyword_terms, RetrievalSubTimingMetrics, SearchFlags,
};
use super::KbSearch;

/// Plans the first pass and records it as a step. Returns the plan and the
/// catalog it was drawn from, which is empty when it could not be loaded.
pub(super) async fn first_plan(
    search: KbSearch<'_>,
    search_flags: SearchFlags,
    planner_turn: &mut PlannerTurn<'_>,
    timings: &mut RetrievalSubTimingMetrics,
) -> (CorpusSearchPlan, Vec<CorpusDocument>) {
    let planning_start = Instant::now();
    let plan_step = search.turn.recorder.begin_guarded(
        TurnStepKind::Plan,
        if search.turn.focus.narrows() {
            "Planning a search of the documents you named"
        } else {
            "Planning what to search for"
        },
        None,
    );
    let (mut plan, catalog) = match search
        .repository
        .retrieval_catalog(&search.scope.document_ids)
        .await
    {
        Ok(catalog) => {
            let plan = choose_plan(search, &catalog, search_flags, planner_turn, timings).await;
            (plan, catalog)
        }
        Err(error) => {
            warn!(%error, "Could not load retrieval catalog; searching request directly");
            timings.kb_planner_skipped = true;
            (CorpusSearchPlan::fallback(search.turn.message), Vec::new())
        }
    };
    also_search_subject(&mut plan, search.turn);
    search
        .summaries
        .apply(&mut plan, search.turn.message, &catalog);
    timings.kb_hyde_interpretation_ms = elapsed_ms(planning_start);
    // The queries themselves: the one thing a reader can judge a search by.
    plan_step.done(Some(plan.queries.join(" · ")));
    info!(queries = ?plan.queries, opening_documents = ?plan.opening_document_ids, "Corpus retrieval plan");
    (plan, catalog)
}

/// The first plan over a loaded catalog. The ways are tried in this order, and
/// a later one's conversation read runs only when no earlier one matched.
async fn choose_plan(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    search_flags: SearchFlags,
    planner_turn: &mut PlannerTurn<'_>,
    timings: &mut RetrievalSubTimingMetrics,
) -> CorpusSearchPlan {
    let ChatTurn {
        conv_service,
        conversation_id,
        message,
        standalone_question,
        tangent_focus,
        ..
    } = search.turn;
    if let Some(plan) = corpus_plan::ordered_learning_plan(message, catalog) {
        timings.kb_planner_skipped = true;
        plan
    } else if corpus_plan::whole_document_intent(message)
        || standalone_question.is_some_and(corpus_plan::whole_document_intent)
        || corpus_plan::has_section_identifiers(message)
        || standalone_question.is_some_and(corpus_plan::has_section_identifiers)
    {
        // Whole-document, collection-structure, and numbered-clause questions cannot be
        // disambiguated by passage similarity alone, so plan opening documents upfront.
        planned_or_fallback(search, catalog, planner_turn, timings).await
    } else if let Some((plan, anchors)) = planner_skip_plan(
        conv_service,
        conversation_id,
        message,
        tangent_focus,
        catalog,
    )
    .await
    {
        timings.kb_planner_skipped = true;
        info!(
            conversation_id = conversation_id,
            shared_anchor_terms = ?anchors,
            queries = ?plan.queries,
            "retrieval: planner skipped — short message continues the previous turn"
        );
        plan
    } else if needs_prior_turn_planning(
        conv_service,
        conversation_id,
        &search_flags,
        standalone_question,
        message,
    )
    .await
    {
        // Multi-turn follow-ups, returns to earlier turns, and anaphoric
        // prompts without shared immediate anchors need conversation-history
        // planning upfront so indirect entity/document references reach Pass 1.
        planned_or_fallback(search, catalog, planner_turn, timings).await
    } else {
        // Optimistic Pass 1 on standalone first turns: run local hybrid retrieval with
        // zero LLM calls, escalating to the utility planner only if sufficiency falls short.
        timings.kb_planner_skipped = true;
        corpus_plan::fallback_with_catalog(message, catalog)
    }
}

/// Adds the searches for a subject the message itself may not name.
fn also_search_subject(plan: &mut CorpusSearchPlan, turn: ChatTurn<'_>) {
    if let Some(question) = turn.standalone_question {
        plan.also_search(question);
    } else if let Some(focus) = turn.tangent_focus.filter(|focus| focus.is_opening_turn) {
        // Without a rewritten standalone question, a short referential opening
        // question like "can you go more into this?" carries no subject terms
        // of its own, so search the highlighted passage too.
        let message_terms = select_informative_terms(tokenize_keyword_terms(turn.message), 4);
        if message_terms.len() < 3 {
            plan.also_search(&focus.selected_text);
        }
    }
}

/// Loads the utility planner when available, falling back to the local catalog
/// plan when no utility model is configured.
async fn planned_or_fallback(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    planner_turn: &mut PlannerTurn<'_>,
    timings: &mut RetrievalSubTimingMetrics,
) -> CorpusSearchPlan {
    if let Ok(Some(utility)) = (search.container.utility_llm_loader())().await {
        timings.kb_planner_skipped = false;
        planned(search, catalog, utility.as_ref(), planner_turn).await
    } else {
        info!("Utility planner unavailable; using immediate local retrieval plan");
        timings.kb_planner_skipped = true;
        corpus_plan::fallback_with_catalog(search.turn.message, catalog)
    }
}

/// The planner's plan for the first pass, or the local plan when the planner
/// should not be asked or does not answer.
async fn planned(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    utility: &dyn LLMPort,
    planner_turn: &mut PlannerTurn<'_>,
) -> CorpusSearchPlan {
    let history = history_and_shortlist(search, catalog, utility, planner_turn).await;
    corpus_plan::plan(
        utility,
        search.turn.message,
        history.as_deref(),
        catalog,
        &search.summaries.summaries,
        planner_turn,
        search.cancel,
    )
    .await
    .unwrap_or_else(|error| {
        warn!(%error, "Corpus planning failed; using local retrieval plan");
        corpus_plan::fallback_with_catalog(search.turn.message, catalog)
    })
}

/// What comes before a planner call: the conversation it reads, returned, and
/// the shortlist of documents, ranked into `planner_turn` once a turn.
pub(super) async fn history_and_shortlist(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    utility: &dyn LLMPort,
    planner_turn: &mut PlannerTurn<'_>,
) -> Option<String> {
    let history = build_hyde_context_window_for_conversation(
        search.turn.conv_service,
        search.turn.conversation_id,
        search.turn.message,
        utility,
        Some(planner_turn.history_tokens(utility)),
        search.turn.tangent_focus,
    )
    .await;
    corpus_plan::shortlist_candidates(
        search.container.library_search().as_ref(),
        utility,
        search.turn.message,
        history.as_deref(),
        catalog,
        &search.summaries.summaries,
        &search.scope.document_ids,
        planner_turn,
    )
    .await;
    history
}

/// Whether a non-first turn needs conversation-history planning upfront instead
/// of optimistic single-turn Pass 1 retrieval. Clearly self-contained new topics
/// (`!force_followup_mode`, no `standalone_question`, no follow-up/anaphoric cues)
/// keep the zero-LLM Pass 1 fast path and escalate only if sufficiency fails.
async fn needs_prior_turn_planning(
    conv_service: &Arc<dyn ConversationServiceTrait>,
    conversation_id: &str,
    search_flags: &SearchFlags,
    standalone_question: Option<&str>,
    validated_message: &str,
) -> bool {
    let may_need_prior_context = search_flags.force_followup_mode
        || standalone_question.is_some()
        || corpus_plan::looks_like_unanchored_followup(validated_message);
    if !may_need_prior_context {
        return false;
    }
    has_prior_turn(conv_service, conversation_id).await
}

/// Whether the conversation already has a completed assistant reply, meaning the
/// current message has earlier turns available for follow-up resolution.
async fn has_prior_turn(
    conv_service: &Arc<dyn ConversationServiceTrait>,
    conversation_id: &str,
) -> bool {
    conv_service
        .get_conversation(conversation_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|aggregate| {
            aggregate.messages().iter().any(|message| {
                message.role == lattice_core::domain::conversation::MessageRole::Assistant
                    && message.is_completed()
            })
        })
}

/// The plan a skipped planner would have produced, when the message is short
/// and still on the previous turn's topic.
async fn planner_skip_plan(
    conv_service: &Arc<dyn ConversationServiceTrait>,
    conversation_id: &str,
    validated_message: &str,
    tangent_focus: Option<&TangentFocus>,
    catalog: &[CorpusDocument],
) -> Option<(CorpusSearchPlan, Vec<String>)> {
    // Cheap test first: the anchor terms cost a conversation read, and a long
    // message can never qualify.
    if !corpus_plan::is_short_followup_message(validated_message) {
        return None;
    }
    let anchors =
        load_followup_turn_anchor_terms(conv_service, conversation_id, tangent_focus).await;
    corpus_plan::followup_plan(validated_message, &anchors, catalog)
}
