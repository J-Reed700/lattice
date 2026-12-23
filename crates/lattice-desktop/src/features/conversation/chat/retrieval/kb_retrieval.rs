use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::features::conversation::chat::ports::{ChatRecords, ChatRuntime};
use crate::features::conversation::chat::turn_record::TurnStepKind;
use crate::features::conversation::chat::ChatTurn;
use lattice_core::application::contracts::search::RerankOptions;
use lattice_core::application::contracts::search::{SearchResponseDto, SearchResultDto};
use lattice_core::application::contracts::settings::RetrievalTuningSettingsDto;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::application::services::grounded_generation::retrieval_depth;
use lattice_core::domain::qa::hyde::{HyDEInterpretation, QueryType};

use super::corpus_plan::{CorpusSearchPlan, PlannerTurn};
use super::summary_tier::{summary_tier, SummaryTier};

mod correction;
mod planning;
mod scope;

/// What a turn's search works from, settled before its first plan.
#[derive(Clone, Copy)]
struct KbSearch<'a> {
    container: &'a dyn ChatRuntime,
    turn: ChatTurn<'a>,
    repository: &'a dyn ChatRecords,
    scope: &'a super::SpaceDocumentScope,
    summaries: &'a SummaryTier,
    /// The turn's stop button, which the planner's model calls carry.
    cancel: &'a CancellationToken,
}

/// What every pass of a turn's search is held to.
#[derive(Clone, Copy)]
struct PassSettings<'a> {
    /// The first plan, which a retry is still judged against.
    plan: &'a CorpusSearchPlan,
    interpretation: &'a HyDEInterpretation,
    tuning: &'a RetrievalTuningSettingsDto,
    /// How many passages the reranker's shortlist holds.
    candidate_limit: usize,
    /// How many passages the turn keeps.
    kb_search_limit: usize,
}

/// A pass's passages and the verdict on them.
struct Judged {
    response: SearchResponseDto,
    verdict: super::SufficiencyVerdict,
    /// Why the first pass's search failed, when it did.
    search_error: Option<String>,
}

/// Why a turn searches nothing.
struct NothingToSearch {
    /// The reason to give the user, when there is one.
    reason: Option<String>,
    scope_is_linked: bool,
}

pub(super) async fn run_kb_retrieval(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    search_flags: super::SearchFlags,
    // The turn's evidence budget in tokens, and the answering model's
    // characters per token: together, how deep the search reads.
    evidence_tokens: usize,
    chars_per_token: f64,
    tuning: &RetrievalTuningSettingsDto,
    // The turn's stop button, which the planner's model calls carry.
    cancel: &tokio_util::sync::CancellationToken,
    scope_snapshot: Option<&crate::features::conversation::chat::scope::ScopeSnapshot>,
) -> super::KbRetrievalOutcome {
    let kb_start = Instant::now();
    let mut timings = super::RetrievalSubTimingMetrics::default();
    let resolved =
        scope::searchable_scope(container, turn, scope_snapshot, cancel, &mut timings).await;
    let scope = match resolved {
        Ok(scope) => scope,
        Err(nothing) => return searched_nothing(turn.message, kb_start, timings, nothing),
    };

    let repository = container.chat_records();
    let (embedding, passage_chars) =
        load_embedding_and_measure(container, repository.as_ref(), &scope).await;
    let embedding_unavailable_reason = embedding_gap(&embedding);
    if cancel.is_cancelled() {
        return searched_nothing(turn.message, kb_start, timings, scope::stopped(&scope));
    }
    let kb_search_limit = search_limit(passage_chars, evidence_tokens, chars_per_token);
    let summaries = summary_tier(container, turn.message, &scope).await;

    let search = KbSearch {
        container,
        turn,
        repository: repository.as_ref(),
        scope: &scope,
        summaries: &summaries,
        cancel,
    };
    let (interpretation, mut found) =
        find_passages(search, search_flags, kb_search_limit, tuning, &mut timings).await;
    timings.kb_sufficient = Some(found.verdict.sufficient);
    add_section_context(search, &mut found.response, kb_search_limit).await;
    cite_and_report(
        search,
        interpretation,
        found,
        embedding_unavailable_reason,
        kb_start,
        timings,
    )
    .await
}

/// Overlap cold embedding load with the mean-chunk-chars query so an empty
/// space or focus-blocked turn never wakes the embedding model.
async fn load_embedding_and_measure(
    container: &dyn ChatRuntime,
    repository: &dyn ChatRecords,
    scope: &super::SpaceDocumentScope,
) -> (
    lattice_core::shared::error::Result<Arc<dyn EmbeddingPort>>,
    lattice_core::shared::error::Result<Option<usize>>,
) {
    tokio::join!(
        container.get_or_load_embedding(),
        repository.retrieval_mean_chunk_chars(&scope.document_ids),
    )
}

/// Why the embedding model is unavailable, when it did not load.
fn embedding_gap(
    embedding: &lattice_core::shared::error::Result<Arc<dyn EmbeddingPort>>,
) -> Option<String> {
    let error = embedding.as_ref().err()?;
    tracing::debug!(
        error = %error,
        "Embedding model not available for RAG — keyword search only"
    );
    Some("the embedding model is not ready".to_string())
}

/// How deep to read: as many passages as the evidence budget can carry, at
/// what a passage of this library actually measures.
fn search_limit(
    passage_chars: lattice_core::shared::error::Result<Option<usize>>,
    evidence_tokens: usize,
    chars_per_token: f64,
) -> usize {
    let passage_chars = match passage_chars {
        Ok(measured) => measured,
        Err(error) => {
            warn!(%error, "Could not measure passage length; assuming the chunker's target");
            None
        }
    };
    retrieval_depth(evidence_tokens, passage_chars, chars_per_token)
}

/// Plans, searches and reranks, judges what came back, and retries once if
/// that falls short.
async fn find_passages(
    search: KbSearch<'_>,
    search_flags: super::SearchFlags,
    kb_search_limit: usize,
    tuning: &RetrievalTuningSettingsDto,
    timings: &mut super::RetrievalSubTimingMetrics,
) -> (HyDEInterpretation, Judged) {
    // One turn's use of the planner: the shortlist search runs once however
    // many times the turn plans.
    let planner_health = search.container.planner_health();
    let mut planner_turn = PlannerTurn::with_health(&planner_health);
    let (plan, catalog) =
        planning::first_plan(search, search_flags, &mut planner_turn, timings).await;
    let interpretation = HyDEInterpretation::raw_only(
        search.turn.message.to_string(),
        if search_flags.force_followup_mode {
            QueryType::Followup
        } else {
            QueryType::Question
        },
    );
    let pass = PassSettings {
        plan: &plan,
        interpretation: &interpretation,
        tuning,
        // The shortlist the reranker gets to see. The corrective pass reuses it so
        // both passes contribute the same number of candidates to the fusion.
        candidate_limit: RerankOptions::candidate_pool(kb_search_limit),
        kb_search_limit,
    };
    let (response, reranked, search_error) = search_and_rerank(search, pass, timings).await;
    let verdict = judge_first_pass(search.turn, pass, &response.results, reranked, timings);
    let first = Judged {
        response,
        verdict,
        search_error,
    };
    let found =
        correction::retry_if_short(search, &catalog, pass, first, &mut planner_turn, timings).await;
    (interpretation, found)
}

/// Searches the plan and reranks what it found. Also says whether the
/// cross-encoder scored the passages, and why the search failed if it did.
async fn search_and_rerank(
    search: KbSearch<'_>,
    pass: PassSettings<'_>,
    timings: &mut super::RetrievalSubTimingMetrics,
) -> (SearchResponseDto, bool, Option<String>) {
    let search_start = Instant::now();
    let searched_documents = search.scope.document_ids.len();
    let search_step = search.turn.recorder.begin_guarded(
        TurnStepKind::SearchDocuments,
        if search.turn.focus.narrows() {
            "Searching the documents you named"
        } else {
            "Searching your documents"
        },
        Some(format!(
            "{searched_documents} {}",
            if searched_documents == 1 {
                "document"
            } else {
                "documents"
            }
        )),
    );
    let response = super::corpus_plan::retrieve(
        search.repository,
        search.container.library_search().as_ref(),
        search.turn.message,
        pass.plan,
        search.scope,
        pass.candidate_limit,
    )
    .await;
    timings.kb_search_plan_ms = super::elapsed_ms(search_start);
    timings.kb_query_execution_ms = timings.kb_search_plan_ms;
    let (response, search_error) = match response {
        Ok(response) => {
            search_step.done(Some(passage_count_line(&response.results)));
            (response, None)
        }
        Err(error) => {
            warn!(%error, "Document retrieval failed");
            search_step.failed(Some(error.to_string()));
            (super::empty_search_response(), Some(error.to_string()))
        }
    };
    let (response, reranked) = rerank_pass(
        search.container,
        &pass.plan.queries.join(" "),
        pass.interpretation,
        response,
        pass.kb_search_limit,
        pass.tuning,
        timings,
    )
    .await;
    (response, reranked, search_error)
}

/// The local verdict on the first pass, noted on the turn and logged.
fn judge_first_pass(
    turn: ChatTurn<'_>,
    pass: PassSettings<'_>,
    results: &[SearchResultDto],
    reranked: bool,
    timings: &mut super::RetrievalSubTimingMetrics,
) -> super::SufficiencyVerdict {
    let sufficiency_start = Instant::now();
    let verdict = super::assess_sufficiency(
        results,
        pass.plan,
        pass.tuning,
        reranked,
        pass.kb_search_limit,
    );
    timings.kb_sufficiency_ms = super::elapsed_ms(sufficiency_start);
    turn.recorder.note(
        TurnStepKind::Sufficiency,
        "Judging whether that is enough",
        None,
        Some(sufficiency_line(&verdict)),
    );
    info!(
        conversation_id = turn.conversation_id,
        sufficient = verdict.sufficient,
        top_score = verdict.top_score,
        spread = verdict.spread,
        term_coverage = verdict.term_coverage,
        reranked = reranked,
        result_count = results.len(),
        reasons = ?verdict.reasons,
        "retrieval: sufficiency verdict"
    );
    verdict
}

/// The first `kb_search_limit` passages are the hits, in rank order. Every
/// hit's section neighbours follow them as context, which the prompt's
/// evidence budget carries only in the room the hits leave: a neighbour
/// never displaces a hit.
async fn add_section_context(
    search: KbSearch<'_>,
    response: &mut SearchResponseDto,
    kb_search_limit: usize,
) {
    if let Err(error) = super::corpus_plan::append_context(
        search.repository,
        &mut response.results,
        &search.scope.document_ids,
        kb_search_limit,
    )
    .await
    {
        warn!(%error, "Could not read the hits' section context");
    }
    response.total = response.results.len();
}

/// Cites the passages and reports the turn's search.
async fn cite_and_report(
    search: KbSearch<'_>,
    interpretation: HyDEInterpretation,
    mut found: Judged,
    embedding_unavailable_reason: Option<String>,
    kb_start: Instant,
    mut timings: super::RetrievalSubTimingMetrics,
) -> super::KbRetrievalOutcome {
    // RRF scores are ranks, not probabilities. A cosine cutoff must never be
    // applied to them or used to claim the documents are unavailable.
    let low_confidence = found.response.results.is_empty();

    let sources = cite(search, &found.response.results, &mut timings).await;
    let searched = found.search_error.is_none();
    if let Some(reason) = embedding_unavailable_reason {
        if sources.is_empty() {
            found.search_error.get_or_insert(reason);
        }
    }
    timings.kb_total_ms = super::elapsed_ms(kb_start);

    super::KbRetrievalOutcome {
        interpretation,
        search_response: found.response,
        sources,
        low_confidence,
        kb_unavailable_reason: found.search_error,
        searched,
        timings,
        // The exact set the hard filter allows. Reported to the UI verbatim so
        // "Searched N documents" is a fact, not a corpus-sized guess.
        searched_documents: search.scope.document_ids.len(),
        scope_is_linked: scope::is_linked(search.scope),
        sufficiency: Some(found.verdict),
    }
}

/// Builds the passages' citations and records which documents the
/// conversation drew on.
async fn cite(
    search: KbSearch<'_>,
    results: &[SearchResultDto],
    timings: &mut super::RetrievalSubTimingMetrics,
) -> Vec<SourceDto> {
    let build_sources_start = Instant::now();
    let sources = {
        let raw =
            super::build_source_citations(results, search.container, search.turn.highlight_terms)
                .await;
        super::deduplicate_sources(raw)
    };
    timings.kb_build_sources_ms = super::elapsed_ms(build_sources_start);

    if !results.is_empty() {
        let persist_refs_start = Instant::now();
        if let Err(e) = super::persist_document_references(
            search.turn.conv_service,
            search.turn.conversation_id,
            results,
        )
        .await
        {
            warn!(error = %e, "Failed to persist conversation document references");
        }
        timings.kb_persist_references_ms = super::elapsed_ms(persist_refs_start);
    }
    sources
}

/// Reranks a pass's pool, and says whether the cross-encoder's scores were
/// applied: a reranker not downloaded, or one that failed, leaves the pool in
/// its fused order. Every plan is reranked; `finalize_rerank` keeps an
/// ordered reading's leading openings where the plan put them.
async fn rerank_pass(
    container: &dyn ChatRuntime,
    query: &str,
    interpretation: &lattice_core::domain::qa::hyde::HyDEInterpretation,
    mut response: SearchResponseDto,
    evidence_limit: usize,
    tuning: &RetrievalTuningSettingsDto,
    timings: &mut super::RetrievalSubTimingMetrics,
) -> (SearchResponseDto, bool) {
    bound_leading_structural(&mut response.results, evidence_limit);
    let rerank_start = Instant::now();
    let reranked =
        super::apply_rerank_stage(container, query, interpretation, response, None, tuning).await;
    timings.kb_rerank_ms += super::elapsed_ms(rerank_start);
    reranked
}

/// Ordered reading earns at most half of the passages the turn keeps. A pool
/// laid out for the reranker's wider shortlist can lead with more section
/// lookups and openings than that, and `finalize_rerank` pins the whole
/// leading run, so the cut to `evidence_limit` would keep nothing searched
/// for. Past the half they lose their pinned place and compete on relevance.
fn bound_leading_structural(results: &mut Vec<SearchResultDto>, evidence_limit: usize) {
    let leading = results
        .iter()
        .take_while(|result| super::rerank::is_structural_result(result))
        .count();
    let pinned = evidence_limit.div_ceil(2);
    if leading > pinned {
        let unpinned: Vec<_> = results.drain(pinned..leading).collect();
        results.extend(unpinned);
    }
}

fn passage_count_line(results: &[SearchResultDto]) -> String {
    if results.is_empty() {
        return "nothing".to_string();
    }
    let files = results
        .iter()
        .filter_map(|result| result.document_id.as_deref())
        .collect::<HashSet<_>>()
        .len()
        .max(1);
    format!(
        "{} {} from {} {}",
        results.len(),
        if results.len() == 1 {
            "passage"
        } else {
            "passages"
        },
        files,
        if files == 1 { "file" } else { "files" }
    )
}

/// The sufficiency verdict in one line, for people: a sufficient verdict in
/// three words, an insufficient one with its reasons.
fn sufficiency_line(verdict: &super::SufficiencyVerdict) -> String {
    if verdict.sufficient {
        return "enough support".to_string();
    }
    if verdict.reasons.is_empty() {
        return "not enough support".to_string();
    }
    let reasons: Vec<&str> = verdict
        .reasons
        .iter()
        .map(|code| super::sufficiency_reason::readable(code))
        .collect();
    format!("not enough support: {}", reasons.join(", "))
}

/// What a search that read nothing reports: no passages, low confidence, and
/// the reason to give the user when there is one.
fn searched_nothing(
    message: &str,
    kb_start: Instant,
    mut timings: super::RetrievalSubTimingMetrics,
    nothing: NothingToSearch,
) -> super::KbRetrievalOutcome {
    timings.kb_total_ms = super::elapsed_ms(kb_start);
    super::KbRetrievalOutcome {
        interpretation: HyDEInterpretation::raw_only(message.to_string(), QueryType::Question),
        search_response: super::empty_search_response(),
        sources: Vec::new(),
        low_confidence: true,
        kb_unavailable_reason: nothing.reason,
        searched: false,
        timings,
        searched_documents: 0,
        scope_is_linked: nothing.scope_is_linked,
        sufficiency: None,
    }
}

#[cfg(test)]
#[path = "kb_retrieval_tests.rs"]
mod tests;
