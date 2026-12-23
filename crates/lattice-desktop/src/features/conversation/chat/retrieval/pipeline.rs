use super::*;
use crate::features::conversation::chat::fetch_memory::{Delivery, FetchMemory};
use crate::features::conversation::chat::turn_record::{TurnStepKind, TurnStepLinkDto};
use crate::features::conversation::chat::web_steps::{self, result_count_line};
use std::time::Duration;

use lattice_core::domain::qa::hyde::HyDEInterpretation;

mod external_lookup;
mod external_phase;
mod gate;
mod library;
mod web_pages;

use external_phase::{ExternalLookup, ExternalPhaseOutcome};

/// What one turn's retrieval works from. None of it changes while the turn is
/// retrieved; what is found goes into the [`RetrievalPipelineOutcome`].
struct TurnRetrieval<'a> {
    container: &'a dyn ChatRuntime,
    turn: ChatTurn<'a>,
    settings: &'a SettingsDto,
    router_decision: &'a RouterDecisionOutcome,
    search_flags: SearchFlags,
    conversation_document_context: &'a [lattice_core::domain::conversation::DocumentReference],
    attachment_digest: Option<&'a str>,
    scope_snapshot: Option<&'a crate::features::conversation::chat::scope::ScopeSnapshot>,
    /// The turn's stop button, resolved once from the runtime above.
    cancellation: Arc<crate::features::conversation::chat::cancellation::TurnCancellationRegistry>,
}

impl TurnRetrieval<'_> {
    fn plan(&self) -> RetrievalPlan {
        RetrievalPlan::from_router(
            &self.settings.llm.router,
            self.router_decision,
            self.turn.message,
            self.search_flags,
        )
    }

    fn cancelled(&self) -> bool {
        self.cancellation.is_cancel_requested(self.turn.request_id)
    }
}

/// What the library search came to, as the external-lookup gate reads it.
#[derive(Clone, Copy)]
struct LibraryResult {
    /// The turn went to the library, whether or not it could be searched.
    attempted: bool,
    /// A search ran to its end there.
    searched: bool,
    has_results: bool,
    low_confidence: bool,
}

impl LibraryResult {
    const NOT_SEARCHED: Self = Self {
        attempted: false,
        searched: false,
        has_results: false,
        low_confidence: true,
    };
}

/// Retrieval for one turn. Cancellation is checked at phase boundaries rather
/// than by racing the phases, since a search dropped mid-await would abandon
/// work the pipeline cannot clean up; the caller turns a cancelled outcome
/// into the cancellation error.
pub(in crate::features::conversation::chat) async fn run_retrieval_pipeline(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    settings: &SettingsDto,
    router_decision: &RouterDecisionOutcome,
    search_flags: SearchFlags,
    conversation_document_context: &[lattice_core::domain::conversation::DocumentReference],
    evidence: EvidenceBudget,
    attachment_digest: Option<&str>,
    scope_snapshot: Option<&crate::features::conversation::chat::scope::ScopeSnapshot>,
) -> RetrievalPipelineOutcome {
    let retrieval_start = Instant::now();
    let mut outcome = unsearched_outcome(turn.message, evidence);
    // A closed-book turn stops here, before a model is loaded or a scope is
    // resolved. Gating each search below instead would leave the next path
    // added to this function open by default.
    if search_flags.closed_book {
        return outcome;
    }
    let retrieval = TurnRetrieval {
        container,
        turn,
        settings,
        router_decision,
        search_flags,
        conversation_document_context,
        attachment_digest,
        scope_snapshot,
        cancellation: container.turn_cancellation(),
    };

    let mut plan = retrieval.plan();
    outcome.short_circuit_response = plan.short_circuit_response.take();
    if retrieval.cancelled() {
        return outcome;
    }

    let evidence_left = retrieval.read_followup(&mut plan, &mut outcome).await;
    let external = retrieval.external_lookup(&plan, evidence_left);
    let library_search = retrieval.library_search(evidence_left.remaining());
    // The phase below is the long one — KB retrieval with its corrective
    // retries, and wiki/web lookups over the network.
    if retrieval.cancelled() {
        return outcome;
    }

    let lookups = external.lookups(&plan, &outcome);
    let (library_searched, mut external_phase) = external
        .run_with_library(lookups, library_search, &outcome.interpretation)
        .await;
    let library = retrieval.take_in_library(&plan, &mut outcome, library_searched);

    let gate = retrieval.external_gate(&plan, &outcome, library);
    if retrieval.cancelled() {
        return outcome;
    }
    if external_phase.is_none() && lookups.still_owes_external(&outcome, gate.allowed) {
        external_phase = external
            .run_unless_stopped(&outcome.interpretation, gate.reason)
            .await;
        if external_phase.is_none() {
            return outcome;
        }
    }

    retrieval.merge_external(&mut outcome, external_phase, gate.allowed);
    outcome.sub_timings.total_ms = elapsed_ms(retrieval_start);
    log_sub_timings(&outcome.sub_timings, lookups.kb_alongside_external);
    outcome
}

/// The outcome before anything is searched: the message as written, and
/// nothing found.
fn unsearched_outcome(
    validated_message: &str,
    evidence: EvidenceBudget,
) -> RetrievalPipelineOutcome {
    RetrievalPipelineOutcome {
        short_circuit_response: None,
        interpretation: HyDEInterpretation::raw_only(
            validated_message.to_string(),
            QueryType::Question,
        ),
        search_response: lattice_core::application::contracts::search::SearchResponseDto {
            results: vec![],
            total: 0,
            query_time_ms: 0,
        },
        followup_context: None,
        web_context: Vec::new(),
        web_search_error: None,
        kb_unavailable_reason: None,
        kb_attempted: false,
        sources: Vec::new(),
        evidence,
        sub_timings: RetrievalSubTimingMetrics::default(),
        searched_documents: 0,
        scope_is_linked: false,
        sufficiency: None,
        pages_read: FetchMemory::default(),
        web_queries: Vec::new(),
    }
}

/// The turn's retrieval timings, logged only when retrieval ran to its end.
fn log_sub_timings(timings: &RetrievalSubTimingMetrics, kb_alongside_external: bool) {
    info!(
        kb_total_ms = timings.kb_total_ms,
        kb_scope_load_ms = timings.kb_scope_load_ms,
        kb_hyde_interpretation_ms = timings.kb_hyde_interpretation_ms,
        kb_search_plan_ms = timings.kb_search_plan_ms,
        kb_shortlist_planning_ms = timings.kb_shortlist_planning_ms,
        kb_query_execution_ms = timings.kb_query_execution_ms,
        kb_merge_shortlist_gate_ms = timings.kb_merge_shortlist_gate_ms,
        kb_post_filters_ms = timings.kb_post_filters_ms,
        kb_rerank_ms = timings.kb_rerank_ms,
        kb_sufficiency_ms = timings.kb_sufficiency_ms,
        kb_corrective_retry_ms = timings.kb_corrective_retry_ms,
        kb_corrective_retries = timings.kb_corrective_retries,
        kb_sufficient = ?timings.kb_sufficient,
        kb_planner_skipped = timings.kb_planner_skipped,
        kb_build_sources_ms = timings.kb_build_sources_ms,
        kb_persist_references_ms = timings.kb_persist_references_ms,
        external_hyde_interpretation_ms = timings.external_hyde_interpretation_ms,
        wiki_search_ms = timings.wiki_search_ms,
        web_search_ms = timings.web_search_ms,
        kb_alongside_external = kb_alongside_external,
        total_ms = timings.total_ms,
        "retrieval: sub timing metrics"
    );
}

/// Minimum prompt budget worth opening a web page for; below this floor the
/// turn answers from search snippets rather than clipping a page to a fragment.
const MIN_USEFUL_PAGE_CHARS: usize = 400;

/// Minimum extracted visible characters for a fetched web page to count as
/// readable content rather than a short paywall notice ("Subscribe to continue
/// reading…"), login gate, or empty JS shell. A standard search snippet carries
/// ~240 characters, so keeping this floor at 250 prevents thin paywall stubs
/// from displacing real search results while preserving concise multi-paragraph
/// technical docs (250–399 chars) that exceed a snippet.
const MIN_EXTRACTED_PAGE_CHARS: usize = 250;

/// One web result's page, as much of it as the prompt had room for.
struct FetchedPage {
    text: String,
    word_count: usize,
    /// How many characters of the page the prompt carries, when that is not
    /// all of them. The rest is held in the turn's fetch memory.
    clipped_at: Option<usize>,
}

/// What came of trying to read one web result.
enum PageOutcome {
    Read(FetchedPage),
    /// Why it could not be read. Said in the prompt, so the model does not
    /// spend a round finding out for itself.
    Unreadable(String),
}

/// A failed or empty page is replaced by the next result down, so that one
/// blocked site does not cost the turn a page. Bounded, because every wave
/// waits on the network.
const MAX_PAGE_FETCH_WAVES: usize = 3;

/// The least of a page worth carrying when it cannot go whole: a few
/// screens of article text, enough to answer from. A page given this or more
/// and cut short says so, and the rest is read by offset.
const USEFUL_PAGE_SHARE_CHARS: usize = 8_000;

/// A useful share of a page within `budget_chars`: the whole budget when it is
/// smaller than the usual share, so a small window still reads one page.
fn useful_page_share(budget_chars: usize) -> usize {
    USEFUL_PAGE_SHARE_CHARS.min(budget_chars)
}

/// How many more pages a budget of `budget_chars` has a useful share for:
/// the pages opened next, in rank order. The pages read are then given room
/// by rank (see [`page_budget::by_rank`]), and a wave that leaves room opens
/// more; one that does not, none.
fn pages_the_budget_carries(budget_chars: usize) -> usize {
    if budget_chars < MIN_USEFUL_PAGE_CHARS {
        return 0;
    }
    (budget_chars / useful_page_share(budget_chars)).max(1)
}

/// One external search, ready to merge into the outcome.
#[derive(Debug, Default)]
pub(super) struct ExternalSearchResult {
    pub(super) sources: Vec<SourceDto>,
    /// Prompt context, numbered only once the turn's sources are final.
    pub(super) context: Vec<WebContextItem>,
    /// Surfaced to the prompt. Web search only: wiki failures are just logged.
    pub(super) error: Option<String>,
    pub(super) elapsed_ms: u64,
    /// Every page this search tried to open, readable or not, for the tool
    /// loop to start from.
    pub(super) pages: crate::features::conversation::chat::fetch_memory::FetchMemory,
    /// The queries it ran: the one it was given, then a deep search's own.
    pub(super) queries: Vec<String>,
}

/// Merges wiki results first: citations are appended, and the wiki context is
/// used only while no web context exists.
pub(super) fn attach_wiki_results(
    outcome: &mut RetrievalPipelineOutcome,
    wiki: ExternalSearchResult,
) {
    outcome.sub_timings.wiki_search_ms = wiki.elapsed_ms;
    if !wiki.sources.is_empty() {
        let wiki_source_count = wiki.sources.len();
        outcome.sources.extend(wiki.sources);
        outcome.sources = deduplicate_sources(std::mem::take(&mut outcome.sources));
        info!(
            wiki_source_count = wiki_source_count,
            merged_source_count = outcome.sources.len(),
            "Forced wiki citations attached"
        );
    }
    if outcome.web_context.is_empty() {
        outcome.web_context = wiki.context;
    }
}

/// What the prompt says about one web result's page. It says outright whether
/// the text is the whole page, so the model neither fetches a page it has nor
/// retries one that failed.
fn render_page_body(page: Option<&PageOutcome>) -> String {
    match page {
        Some(PageOutcome::Read(page)) => match page.clipped_at {
            None => format!(
                "\nPage content ({} words — complete; this is the whole page and there is nothing more to fetch):\n{}",
                page.word_count, page.text
            ),
            Some(shown) => format!(
                "\nPage content ({} words; the first {} characters are shown, as much as this prompt has room for — call fetch_url_content with this URL and offset={} for the rest):\n{}",
                page.word_count, shown, shown, page.text
            ),
        },
        Some(PageOutcome::Unreadable(reason)) => format!(
            "\nPage could not be read ({reason}). Only the snippet above is available. Do not fetch this URL; it will fail the same way."
        ),
        None => String::new(),
    }
}

pub(super) fn attach_web_results(
    outcome: &mut RetrievalPipelineOutcome,
    web: ExternalSearchResult,
) {
    outcome.sub_timings.web_search_ms = web.elapsed_ms;
    outcome.pages_read.absorb(web.pages);
    outcome.web_queries.extend(web.queries);
    if web.error.is_some() {
        outcome.web_search_error = web.error;
    }
    if !web.sources.is_empty() {
        let web_source_count = web.sources.len();
        outcome.sources.extend(web.sources);
        outcome.sources = deduplicate_sources(std::mem::take(&mut outcome.sources));
        info!(
            web_source_count = web_source_count,
            merged_source_count = outcome.sources.len(),
            "Forced web search citations attached"
        );
    }
    outcome.web_context.extend(web.context);
}

#[cfg(test)]
mod page_rendering_tests;
