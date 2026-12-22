//! The one replanned retry of a turn whose first pass fell short.

use std::collections::HashSet;
use std::time::Instant;

use tracing::{info, warn};

use crate::features::conversation::chat::turn_record::TurnStepKind;
use lattice_core::application::contracts::search::{
    CorpusDocument, SearchResponseDto, SearchResultDto,
};

use super::super::corpus_plan::{self, CorrectionRequest, PlannerTurn};
use super::super::{assess_sufficiency, elapsed_ms, RetrievalSubTimingMetrics};
use super::{
    passage_count_line, planning, rerank_pass, sufficiency_line, Judged, KbSearch, PassSettings,
};

/// Corrective retrieval. One local verdict, and at most one replanned retry
/// when it fails — a loop that could run twice is a loop that will run twice
/// on the turn a user is already waiting on. The first pass comes back as it
/// was unless the retry found passages to add.
pub(super) async fn retry_if_short(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    pass: PassSettings<'_>,
    first: Judged,
    planner_turn: &mut PlannerTurn<'_>,
    timings: &mut RetrievalSubTimingMetrics,
) -> Judged {
    // A first pass that errored outright failed in the search engine, not in the
    // query. Replanning the words would not reach a vector index that is down.
    let can_retry = pass.tuning.sufficiency_retry_enabled
        && first.search_error.is_none()
        && !catalog.is_empty();
    if first.verdict.sufficient || !can_retry {
        return first;
    }
    let retry_start = Instant::now();
    let corrective_step = search.turn.recorder.begin_guarded(
        TurnStepKind::CorrectiveSearch,
        "Searching again with a different plan",
        None,
    );
    let correction = CorrectionRequest {
        queries_already_tried: pass.plan.queries.clone(),
        top_result_titles: top_result_titles(&first.response.results),
        why_insufficient: first.verdict.reasons.clone(),
        more_titles_not_shown: 0,
    };
    let retry = corrective_pass(
        search,
        catalog,
        &correction,
        pass.candidate_limit,
        planner_turn,
    )
    .await;
    let found = if let Some((second_pass, retry_queries)) = retry {
        let found = fuse_and_judge(search, pass, first, second_pass, &retry_queries, timings).await;
        corrective_step.done(Some(format!(
            "{} · {}",
            passage_count_line(&found.response.results),
            sufficiency_line(&found.verdict)
        )));
        found
    } else {
        // No planner, or a plan that only repeated what failed: the first pass's
        // evidence stands.
        corrective_step.done(Some("no better plan to try".to_string()));
        first
    };
    timings.kb_corrective_retry_ms = elapsed_ms(retry_start);
    found
}

/// Fuses the retry's passages into the first pass's, reranks the union and
/// judges it.
async fn fuse_and_judge(
    search: KbSearch<'_>,
    pass: PassSettings<'_>,
    first: Judged,
    second_pass: SearchResponseDto,
    retry_queries: &[String],
    timings: &mut RetrievalSubTimingMetrics,
) -> Judged {
    let mut response = first.response;
    let first_count = response.results.len();
    let second_count = second_pass.results.len();
    let first_results = std::mem::take(&mut response.results);
    response.results = corpus_plan::fuse_passes(
        search.container.library_search().as_ref(),
        first_results,
        second_pass.results,
        pass.candidate_limit,
    );
    response.total = response.results.len();
    let (response, reranked) = rerank_pass(
        search.container,
        &[pass.plan.queries.as_slice(), retry_queries]
            .concat()
            .join(" "),
        pass.interpretation,
        response,
        pass.kb_search_limit,
        pass.tuning,
        timings,
    )
    .await;
    // Judged against the original plan: the retry chose different
    // wording, but what the turn owed the user has not changed.
    let verdict = assess_sufficiency(
        &response.results,
        pass.plan,
        pass.tuning,
        reranked,
        pass.kb_search_limit,
    );
    timings.kb_corrective_retries = 1;
    timings.kb_planner_skipped = false;
    info!(
        conversation_id = search.turn.conversation_id,
        first_pass_queries = ?pass.plan.queries,
        retry_queries = ?retry_queries,
        first_pass_results = first_count,
        retry_results = second_count,
        fused_results = response.results.len(),
        now_sufficient = verdict.sufficient,
        top_score = verdict.top_score,
        spread = verdict.spread,
        term_coverage = verdict.term_coverage,
        reasons = ?verdict.reasons,
        "retrieval: corrective pass"
    );
    Judged {
        response,
        verdict,
        search_error: first.search_error,
    }
}

/// The one replanned retry. Returns `None` whenever it cannot improve on the
/// first pass — no planner, a plan that only repeats failed queries, or a
/// failed search — so the caller keeps the evidence it already has.
async fn corrective_pass(
    search: KbSearch<'_>,
    catalog: &[CorpusDocument],
    correction: &CorrectionRequest,
    limit: usize,
    planner_turn: &mut PlannerTurn<'_>,
) -> Option<(SearchResponseDto, Vec<String>)> {
    let validated_message = search.turn.message;
    let Ok(Some(utility)) = (search.container.utility_llm_loader())().await else {
        info!("Corrective retrieval skipped: no utility planner is available");
        return None;
    };
    // The shortlist benefits from summaries when escalating, while the correction prompt itself
    // carries no summaries.
    let history =
        planning::history_and_shortlist(search, catalog, utility.as_ref(), planner_turn).await;
    let retry_plan = match corpus_plan::plan_correction(
        utility.as_ref(),
        validated_message,
        history.as_deref(),
        catalog,
        correction,
        planner_turn,
        search.cancel,
    )
    .await
    {
        Ok(plan) => plan,
        Err(error) => {
            warn!(%error, "Corrective retrieval planning failed; keeping first-pass evidence");
            return None;
        }
    };
    match corpus_plan::retrieve(
        search.repository,
        search.container.library_search().as_ref(),
        validated_message,
        &retry_plan,
        search.scope,
        limit,
    )
    .await
    {
        Ok(response) => Some((response, retry_plan.queries)),
        Err(error) => {
            warn!(%error, "Corrective retrieval search failed; keeping first-pass evidence");
            None
        }
    }
}

/// Titles the first pass surfaced, deduplicated and best first, so the
/// corrective planner can see what it already reached and steer somewhere
/// else. All of them: the planner's prompt shows what its room holds and
/// counts the rest.
fn top_result_titles(results: &[SearchResultDto]) -> Vec<String> {
    let mut seen = HashSet::new();
    results
        .iter()
        .filter(|result| seen.insert(result.title.as_str()))
        .map(|result| result.title.clone())
        .collect()
}
