use crate::features::conversation::chat::ports::{ChatRuntime, TangentFocus};
use crate::features::conversation::chat::router::RouterAction;
use lattice_core::application::contracts::search::{SearchResponseDto, SearchResultDto};
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::contracts::settings::{
    RetrievalTuningSettingsDto, RouterSettingsDto,
};
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::contracts::tools::WikiSearchOutput;
use lattice_core::application::contracts::web::WebSearchResult;
use lattice_core::application::services::context_assembler::EvidenceBudget;
use lattice_core::domain::qa::hyde::QueryType;
use lattice_core::shared::error::Result;
use lattice_core::shared::text::safe_truncate;
use lattice_core::shared::text::select_informative_terms;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use tracing::{debug, info, warn};

use super::{elapsed_ms, ChatTurn, SearchFlags};
mod conversation_helpers;
mod corpus_plan;
pub(super) use corpus_plan::fused_search;
pub(crate) use corpus_plan::PlannerHealth;
mod external_query;
pub(super) use external_query::search_text_without_url_tracking;
mod followup_context;
mod kb_retrieval;
mod keyword;
mod overlap;
pub(in crate::features::conversation::chat) mod page_budget;
mod pipeline;
mod policy;
mod rendered;
pub(in crate::features::conversation::chat) use self::rendered::{Legend, Passage, Rendered};
mod rerank;
mod source_citations;
pub mod source_names;
pub use self::source_citations::WEB_SOURCE_PREFIX;
pub(super) use self::source_citations::{
    drop_unbudgeted_sources, web_context_entries, WebContextItem,
};
#[cfg(test)]
pub(super) use self::tests::empty_pipeline_outcome;
mod sufficiency;
mod summary_tier;
mod tool_format;
use self::conversation_helpers::{
    build_hyde_context_window_for_conversation, persist_document_references,
};
pub(in crate::features::conversation::chat) use self::conversation_helpers::{
    load_recent_document_metadata, load_space_document_scope, record_tool_document_references,
};
#[cfg(test)]
use self::external_query::select_web_search_query;
use self::external_query::{
    select_web_search_query_with_tuning, select_wiki_search_query_with_tuning,
};
#[cfg(test)]
use self::followup_context::extract_turn_anchor_terms;
pub(super) use self::followup_context::FollowupDocument;
use self::followup_context::{build_followup_context, load_followup_turn_anchor_terms};
use self::kb_retrieval::run_kb_retrieval;
use self::keyword::{extract_phrase_terms, normalize_keyword_token, tokenize_keyword_terms};
use self::overlap::tokenize_overlap_terms;
pub(in crate::features::conversation::chat) use self::pipeline::run_retrieval_pipeline;
use self::policy::{
    empty_search_response, intent_web_fallback, kb_can_run_alongside_external,
    should_execute_external_lookup, should_use_external_as_fallback, WebSearchReason,
};
use self::rerank::apply_rerank_stage;
use self::source_citations::build_source_citations;
pub(in crate::features::conversation::chat) use self::source_citations::{
    build_web_source_citations, citation_ids_by_chunk, deduplicate_sources, infer_category,
    merge_tool_sources,
};
use self::sufficiency::assess_sufficiency;
/// The reason codes a [`SufficiencyVerdict`] carries, so the prompt can explain
/// a weak-evidence turn in the same terms the trace records it.
pub(in crate::features::conversation::chat) use self::sufficiency::reason as sufficiency_reason;
pub(super) use self::sufficiency::SufficiencyVerdict;
pub(in crate::features::conversation::chat) use self::tool_format::format_tool_result;

/// The vault-wide space. A conversation in any other space is scoped to the
/// documents linked to it, which is what the retrieval trace reports as
/// `scope: "linked"`.
const DEFAULT_SPACE_ID: &str = "space_general";

const CLARIFY_NO_RECENT_DOCUMENT_PROMPT: &str =
    "I don't see a recent linked document yet. Do you want me to search your documents, or answer this generally?";

/// The post-rerank sufficiency verdict, projected for callers outside the chat
/// feature (the retrieval evaluation harness) and computed by the pipeline's
/// own code.
#[derive(Debug, Clone, PartialEq)]
pub struct RetrievalSufficiency {
    /// False only when a corrective retry could plausibly do better.
    pub sufficient: bool,
    /// Blended score of the best passage. Comparable across runs only when
    /// `reranked` was true for both.
    pub top_score: f32,
    /// `top_score` minus the score at rank five, or minus the last result's
    /// score when fewer came back.
    pub spread: f32,
    /// Fraction of the informative query terms found in the top passages.
    pub term_coverage: f32,
    /// Reason codes, not prose. Empty when nothing was wrong.
    pub reasons: Vec<&'static str>,
}

/// Judges one pass of retrieval from a bare query list, as the keyword-search
/// plan shape (no ordered-reading exemptions). `reranked` must be true only
/// when a cross-encoder rescored the candidates: RRF ranks are not relevance
/// probabilities.
pub fn assess_retrieval_sufficiency(
    results: &[SearchResultDto],
    queries: &[String],
    tuning: &RetrievalTuningSettingsDto,
    reranked: bool,
) -> RetrievalSufficiency {
    let plan = self::corpus_plan::CorpusSearchPlan {
        queries: queries.to_vec(),
        opening_document_ids: Vec::new(),
        start_at_beginning: false,
    };
    let verdict = assess_sufficiency(results, &plan, tuning, reranked, results.len());
    RetrievalSufficiency {
        sufficient: verdict.sufficient,
        top_score: verdict.top_score,
        spread: verdict.spread,
        term_coverage: verdict.term_coverage,
        reasons: verdict.reasons,
    }
}

pub(super) struct RouterDecisionOutcome {
    pub(super) action: RouterAction,
    pub(super) recent_doc_meta: Option<RecentDocumentMetadata>,
    pub(super) clarify_message: Option<String>,
    /// Whether the router's own call (a new search, or the last document) may
    /// start a vault search. False in Explorer turns: the folder is the
    /// subject there, and the library is read when the knowledge-base or web
    /// toggle asks for it.
    pub(super) router_may_search: bool,
}

impl RouterDecisionOutcome {
    /// A fresh search, with no question to ask first.
    pub(super) fn new_search(
        recent_doc_meta: Option<RecentDocumentMetadata>,
        router_may_search: bool,
    ) -> Self {
        Self {
            action: RouterAction::NewSearch,
            recent_doc_meta,
            clarify_message: None,
            router_may_search,
        }
    }
}

#[derive(Debug)]
pub(super) struct RetrievalPipelineOutcome {
    pub(super) short_circuit_response: Option<String>,
    pub(super) interpretation: lattice_core::domain::qa::hyde::HyDEInterpretation,
    pub(super) search_response: lattice_core::application::contracts::search::SearchResponseDto,
    pub(super) followup_context: Option<(FollowupDocument, Vec<SourceDto>)>,
    /// Wiki results first, then web, rendered once the sources are numbered.
    pub(super) web_context: Vec<WebContextItem>,
    pub(super) web_search_error: Option<String>,
    pub(super) kb_unavailable_reason: Option<String>,
    /// Whether the knowledge base was actually searched this turn, as distinct
    /// from searched and found nothing.
    pub(super) kb_attempted: bool,
    pub(super) sources: Vec<SourceDto>,
    /// The evidence budget retrieval was handed, unchanged: what retrieval
    /// fetched is charged against it when the prompt is assembled.
    pub(super) evidence: EvidenceBudget,
    pub(super) sub_timings: RetrievalSubTimingMetrics,
    /// Size of the document set the hard space-scope filter actually allowed.
    /// Not the size of the corpus — a scoped conversation must not claim to
    /// have read the whole vault.
    pub(super) searched_documents: usize,
    /// True when the conversation lives outside the general space, i.e. its
    /// retrieval was scoped to the documents linked to it.
    pub(super) scope_is_linked: bool,
    /// The post-rerank sufficiency verdict for the turn, after any corrective
    /// retry. `None` when knowledge-base retrieval did not run.
    pub(super) sufficiency: Option<SufficiencyVerdict>,
    /// Every web page retrieval tried to open before the model ran. The tool
    /// loop starts from this, so it never re-fetches a page the prompt carries
    /// or retries one that is already known to be blocked.
    pub(super) pages_read: super::fetch_memory::FetchMemory,
    /// Every web search retrieval ran before the model did, the first one
    /// first, so a deep-research turn can tell the model what not to repeat.
    pub(super) web_queries: Vec<String>,
}

impl RetrievalPipelineOutcome {
    /// Puts a turn source's passages ahead of what the library found. From
    /// here they are the same evidence: fitted, numbered, shown and cited as a
    /// library passage is. No document id is shown, so the model reads on with
    /// the source's tools rather than `get_document`.
    pub(super) fn lead_with(
        &mut self,
        passages: Vec<lattice_core::application::ports::turn_source::SourcePassage>,
    ) {
        let results = passages.iter().map(|passage| SearchResultDto {
            id: passage.source.chunk_id.clone(),
            title: passage.label.clone(),
            content: passage.source.content.clone(),
            score: passage.source.score,
            path: None,
            document_id: None,
            position: None,
            vector_score: None,
            bm25_score: None,
            vector_rank: None,
            bm25_rank: None,
            metadata: HashMap::new(),
        });
        self.search_response.results.splice(0..0, results);
        self.sources
            .splice(0..0, passages.into_iter().map(|passage| passage.source));
    }
}

#[derive(Debug, Serialize, Clone, Default, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RetrievalSubTimingMetrics {
    pub kb_total_ms: u64,
    pub kb_scope_load_ms: u64,
    pub kb_hyde_interpretation_ms: u64,
    pub kb_search_plan_ms: u64,
    pub kb_shortlist_planning_ms: u64,
    pub kb_query_execution_ms: u64,
    pub kb_merge_shortlist_gate_ms: u64,
    pub kb_post_filters_ms: u64,
    pub kb_rerank_ms: u64,
    /// Cost of the post-rerank sufficiency check. Local and cheap by design —
    /// if this is ever material, the check is doing too much.
    pub kb_sufficiency_ms: u64,
    /// The whole corrective second pass: replanning, both branches again, and
    /// the second rerank. Zero when no retry ran.
    pub kb_corrective_retry_ms: u64,
    /// 0 or 1. The loop is capped at exactly one replanned retry per turn.
    pub kb_corrective_retries: u32,
    /// The final sufficiency verdict, or `None` when KB retrieval never ran.
    /// Absent is not the same as insufficient.
    pub kb_sufficient: Option<bool>,
    /// True when a short follow-up reused the previous turn's topic and the
    /// planner LLM call was skipped.
    pub kb_planner_skipped: bool,
    pub kb_build_sources_ms: u64,
    pub kb_persist_references_ms: u64,
    /// Wall-clock of external query preparation: the utility model's
    /// interpretation and the web-query rewrite, which run concurrently.
    pub external_hyde_interpretation_ms: u64,
    pub wiki_search_ms: u64,
    /// The web search itself. Query rewriting is counted above, not here.
    pub web_search_ms: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone)]
struct RetrievalPlan {
    route_action: RouterAction,
    should_search_kb: bool,
    should_search_web: bool,
    should_search_wiki: bool,
    short_circuit_response: Option<String>,
}

impl RetrievalPlan {
    fn from_router(
        router_settings: &RouterSettingsDto,
        router_decision: &RouterDecisionOutcome,
        validated_message: &str,
        search_flags: SearchFlags,
    ) -> Self {
        let mut route_action = router_decision.action.clone();
        if search_flags.web_planned() {
            route_action = RouterAction::NewSearch;
        }
        if route_action == RouterAction::Clarify && router_decision.recent_doc_meta.is_none() {
            route_action = RouterAction::NewSearch;
        }

        let short_circuit_response = if route_action == RouterAction::Clarify
            && !search_flags.user_requested_kb
            && !search_flags.web_planned()
            && router_decision.recent_doc_meta.is_some()
        {
            Some(build_router_clarify_response(
                router_settings,
                &router_decision.recent_doc_meta,
                validated_message,
                router_decision.clarify_message.as_deref(),
            ))
        } else {
            None
        };

        Self {
            route_action: route_action.clone(),
            // Web adds to the vault; it never replaces it. A web search the
            // user asked for runs beside the vault search. One the intent
            // step guessed at (`web_fallback`) runs after it, and only when
            // the vault falls short, so the vault has to be searched here or
            // the fallback has nothing to go by. A closed-book turn never
            // reaches this plan.
            should_search_kb: search_flags.user_requested_kb
                || (route_action == RouterAction::NewSearch
                    && (search_flags.force_kb_search
                        || (!search_flags.skip_auto_kb
                            && (router_decision.router_may_search || search_flags.web_planned())))),
            should_search_web: search_flags.web_planned(),
            should_search_wiki: search_flags.force_wiki_search,
            short_circuit_response,
        }
    }
}

#[derive(Debug)]
struct KbRetrievalOutcome {
    interpretation: lattice_core::domain::qa::hyde::HyDEInterpretation,
    search_response: SearchResponseDto,
    sources: Vec<SourceDto>,
    low_confidence: bool,
    kb_unavailable_reason: Option<String>,
    /// Whether a search ran to its end, so that no passages means none matched.
    searched: bool,
    timings: RetrievalSubTimingMetrics,
    /// How many documents the space scope allowed us to search.
    searched_documents: usize,
    /// Whether that scope was a linked-document space rather than the vault.
    scope_is_linked: bool,
    /// The verdict the corrective loop acted on, kept for the turn's trace.
    sufficiency: Option<SufficiencyVerdict>,
}

#[derive(Debug, Clone)]
pub(in crate::features::conversation::chat) struct SpaceDocumentScope {
    pub(in crate::features::conversation::chat) space_id: String,
    pub(in crate::features::conversation::chat) document_ids: HashSet<String>,
}

pub(in crate::features::conversation::chat) fn keep_references_in_scope(
    references: Vec<lattice_core::domain::conversation::DocumentReference>,
    allowed: &HashSet<String>,
) -> Vec<lattice_core::domain::conversation::DocumentReference> {
    references
        .into_iter()
        .filter(|reference| allowed.contains(&reference.document_id))
        .collect()
}

#[derive(Debug, Clone)]
pub(in crate::features::conversation::chat) struct RecentDocumentMetadata {
    pub(in crate::features::conversation::chat) title: String,
}

fn build_router_clarify_response(
    settings: &lattice_core::application::contracts::settings::RouterSettingsDto,
    recent_doc_meta: &Option<RecentDocumentMetadata>,
    _message: &str,
    override_question: Option<&str>,
) -> String {
    if let Some(custom) = override_question {
        if !custom.trim().is_empty() {
            if recent_doc_meta.is_none() && clarify_mentions_previous_document(custom) {
                return CLARIFY_NO_RECENT_DOCUMENT_PROMPT.to_string();
            }
            return custom.to_string();
        }
    }

    let title = recent_doc_meta.as_ref().map(|m| m.title.as_str());

    let Some(title) = title else {
        return CLARIFY_NO_RECENT_DOCUMENT_PROMPT.to_string();
    };

    settings
        .clarify_prompt_template
        .replace("{recent_document_title}", title)
}

fn clarify_mentions_previous_document(text: &str) -> bool {
    let normalized = text.to_lowercase();
    normalized.contains("previous document") || normalized.contains("recent document")
}

pub(super) fn extract_acronym_terms(query: &str) -> std::collections::HashSet<String> {
    query
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
        })
        .filter(|token| {
            let len = token.len();
            (2..=5).contains(&len)
                && token.chars().all(|c| c.is_ascii_uppercase())
                && token.chars().any(|c| c.is_ascii_alphabetic())
        })
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

pub(super) fn extract_acronym_context_terms(
    query: &str,
    hyde_text: Option<&str>,
) -> std::collections::HashSet<String> {
    let mut terms = std::collections::HashSet::new();
    if hyde_text.is_none() || extract_acronym_terms(query).is_empty() {
        return terms;
    }

    let query_terms = tokenize_overlap_terms(query);
    if let Some(hyde) = hyde_text {
        for term in tokenize_overlap_terms(hyde) {
            if term.len() < 4
                || query_terms.contains(&term)
                || !term.chars().any(|c| c.is_ascii_alphabetic())
            {
                continue;
            }
            terms.insert(term);
            if terms.len() >= 20 {
                break;
            }
        }
    }

    terms
}
pub(in crate::features::conversation::chat) use self::source_citations::{
    build_document_part_citation, build_library_source_citations,
};

pub(in crate::features::conversation::chat) use self::tool_format::{
    document_page_room, fetched_page_text_room, render_source_result,
};

#[cfg(test)]
mod tests;
