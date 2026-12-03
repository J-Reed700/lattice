//! Reference search and candidate selection loop for research gaps.

use super::gaps::{filter_independent, ResearchGap};
use super::*;
use crate::references::web_research;
use lattice_core::application::contracts::web::WebSearchResult;
use lattice_core::domain::sourcing::NeedKind;

/// Canonical dedup key for an already-searched need across checkpoints,
/// planner requests, and batch planning.
pub(super) fn need_key(need: &web_research::PlannedNeed) -> String {
    if need.kind == NeedKind::Web {
        need.line()
    } else {
        format!("[{}] {}", need.kind.as_str(), need.line())
    }
}

/// Outcome of attempting `need` and any fallback alternative queries.
pub(super) struct NeedSelection {
    pub reached: bool,
    pub failed: bool,
    pub owner: Vec<String>,
    pub selected: Vec<(WebSearchResult, String)>,
    pub completed_lines: Vec<String>,
}

enum SearchOutcome {
    AlreadySearched,
    Unavailable,
    Found(Vec<web_research::Candidate>),
}

pub(super) struct NeedSearch<'a> {
    pub(super) llm: &'a dyn LLMPort,
    pub(super) context: &'a Context,
    pub(super) gaps: &'a [ResearchGap],
    pub(super) gap_values: &'a [Value],
    pub(super) urls: &'a HashSet<String>,
    pub(super) need: &'a web_research::PlannedNeed,
    pub(super) gap: Option<usize>,
    pub(super) looking: &'a str,
    pub(super) pages_left: bool,
}

struct Selection<'a> {
    llm: &'a dyn LLMPort,
    context: &'a Context,
    gaps: &'a [ResearchGap],
    gap_values: &'a [Value],
    urls: &'a HashSet<String>,
    gap: Option<usize>,
    query: &'a str,
    results: Vec<web_research::Candidate>,
}

/// Runs `need` and, if that yields zero usable selections and alternative
/// queries exist within budget, tries those rewordings (falling back from
/// specialized registry/body kinds to general web search when empty) until
/// one yields selected candidates.
pub(super) async fn select_need_candidates(
    search: &NeedSearch<'_>,
    searched: &mut Searched,
) -> Result<NeedSelection> {
    let mut reached = false;
    let mut failed = false;
    let mut selected = Vec::new();
    let mut owner = Vec::new();
    let mut completed_lines = Vec::new();

    match search_once(
        search.llm,
        search.context,
        search.gap_values,
        searched,
        search.need,
        search.looking,
    )
    .await
    {
        SearchOutcome::AlreadySearched => {}
        SearchOutcome::Unavailable => failed = true,
        SearchOutcome::Found(results) => {
            reached = true;
            completed_lines.push(need_key(search.need));
            (owner, selected) = filter_and_select(Selection {
                llm: search.llm,
                context: search.context,
                gaps: search.gaps,
                gap_values: search.gap_values,
                urls: search.urls,
                gap: search.gap,
                query: &search.need.query,
                results,
            })
            .await?;
        }
    }

    if selected.is_empty() && search.pages_left && !search.need.alternatives.is_empty() {
        'alts: for alt in &search.need.alternatives {
            let mut variants = Vec::new();
            let mut primary_alt = search.need.clone();
            primary_alt.query = alt.clone();
            primary_alt.alternatives = Vec::new();
            variants.push(primary_alt);
            if !matches!(search.need.kind, NeedKind::Web | NeedKind::OfficialDocs) {
                let mut web_alt = search.need.clone();
                web_alt.query = alt.clone();
                web_alt.kind = NeedKind::Web;
                web_alt.identifier = None;
                web_alt.ecosystem = None;
                web_alt.alternatives = Vec::new();
                variants.push(web_alt);
            }
            for variant in variants {
                match search_once(
                    search.llm,
                    search.context,
                    search.gap_values,
                    searched,
                    &variant,
                    search.looking,
                )
                .await
                {
                    SearchOutcome::AlreadySearched => continue,
                    SearchOutcome::Unavailable => {
                        failed = true;
                        continue;
                    }
                    SearchOutcome::Found(results) => {
                        reached = true;
                        completed_lines.push(need_key(&variant));
                        let (ov, sel) = filter_and_select(Selection {
                            llm: search.llm,
                            context: search.context,
                            gaps: search.gaps,
                            gap_values: search.gap_values,
                            urls: search.urls,
                            gap: search.gap,
                            query: &variant.query,
                            results,
                        })
                        .await?;
                        if !sel.is_empty() {
                            owner = ov;
                            selected = sel;
                            break 'alts;
                        }
                    }
                }
            }
        }
    }

    Ok(NeedSelection {
        reached,
        failed,
        owner,
        selected,
        completed_lines,
    })
}

async fn search_once(
    llm: &dyn LLMPort,
    context: &Context,
    gap_values: &[Value],
    searched: &mut Searched,
    need: &web_research::PlannedNeed,
    looking: &str,
) -> SearchOutcome {
    let line = need.line();
    let key = need_key(need);
    if !context
        .searched
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.clone())
    {
        return SearchOutcome::AlreadySearched;
    }
    searched.queries.push(line.clone());
    crate::lesson_progress::stage(looking.to_owned());
    let cost = selection_cost(llm, gap_values);
    let room = web_research::Room {
        tokens: selection_room(llm, &context.topic, &need.query, gap_values),
        cost: &cost,
    };
    let results = match web_research::search_need(context.web.as_ref(), need, room).await {
        Ok(results) => results,
        Err(error) => {
            tracing::warn!(%error, "Lesson reference search unavailable");
            trace::decided(
                Stage::Research,
                &format!("search {line}"),
                "search unavailable",
                &error.to_string(),
            );
            context
                .searched
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
            searched.queries.pop();
            return SearchOutcome::Unavailable;
        }
    };
    trace::decided(
        Stage::Research,
        &format!("search {line}"),
        "searched",
        &format!("{} results", results.len()),
    );
    SearchOutcome::Found(results)
}

async fn filter_and_select(
    selection: Selection<'_>,
) -> Result<(Vec<String>, Vec<(WebSearchResult, String)>)> {
    let (candidates, held): (Vec<web_research::Candidate>, Vec<web_research::Candidate>) =
        selection
            .results
            .into_iter()
            .partition(|candidate| !selection.urls.contains(&identity(&candidate.result.url)));
    for candidate in &held {
        trace::decided(
            Stage::Research,
            &format!("page {}", candidate.result.url),
            "dropped",
            "the course already holds this page",
        );
    }
    let served_gap = selection.gap.and_then(|at| selection.gaps.get(at));
    let (candidates, same_site) = filter_independent(served_gap, candidates);
    for url in &same_site {
        trace::decided(
            Stage::Research,
            &format!("page {url}"),
            "dropped",
            "from an already-held site for an independent source gap",
        );
    }
    let offered: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.result.url.clone())
        .collect();
    let owner: Vec<String> = candidates
        .iter()
        .filter_map(|candidate| candidate.owner.as_ref())
        .map(|owner| owner.domain.clone())
        .collect();
    let selected = select_noted(
        selection.llm,
        &selection.context.topic,
        selection.query,
        selection.gap_values,
        candidates,
    )
    .await?;
    for url in offered
        .iter()
        .filter(|url| !selected.iter().any(|(result, _)| &result.url == *url))
    {
        trace::decided(
            Stage::Research,
            &format!("page {url}"),
            "dropped",
            "the selector did not choose it for the gap",
        );
    }
    Ok((owner, selected))
}
