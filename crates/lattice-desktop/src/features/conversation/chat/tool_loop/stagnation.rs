//! Adapter connecting the tool loop to the core orthogonal [`LoopGuard`].
//!
//! A repeat is judged by what came back (`result_fingerprint`), not only by
//! what was asked: a page asked for again without an offset carries on from
//! the first part not yet shown, so the same call brings new text and is still
//! progress. Consecutive all-error rounds and consecutive all-empty search
//! rounds are tracked separately with distinct stop reasons and steering hints.

use super::call_labels::canonical_tool_name;
use lattice_core::application::ports::llm_port::CompletionInput;
pub(super) use lattice_core::application::services::harness::loop_guard::{
    fingerprint_output, LoopAction, LoopGuard, LoopStopReason, ObservedCall, ToolOutcome,
    SAME_RESULT_LIMIT,
};
use serde_json::Value;

/// One executed tool call and its adapter-classified outcome for
/// [`StagnationGuard`].
#[derive(Debug, Clone)]
pub(super) struct RoundCallObservation {
    pub(super) id: String,
    pub(super) tool: String,
    pub(super) arguments: Value,
    pub(super) outcome: ToolOutcome,
    pub(super) is_search: bool,
}

/// Whether `tool` is a search/discovery tool whose consecutive zero-hit rounds
/// should be tracked by [`LoopGuard`].
pub(super) fn is_search_like_tool(tool: &str) -> bool {
    matches!(
        canonical_tool_name(tool),
        "web_search"
            | "find_sources"
            | "wiki_search"
            | "semantic_search"
            | "search_files"
            | "find_files"
            | "search_folder"
            | "search_conversation_history"
            | "search_saved_knowledge"
    )
}

/// Heuristic classifier for whether a successful search tool result carries no
/// matches / zero results (kept in the desktop adapter so `lattice-core` stays
/// free of tool names and English result phrases).
pub(super) fn is_empty_search_output(tool: &str, output: &str) -> bool {
    if !is_search_like_tool(tool) {
        return false;
    }
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("no results")
        || lower.starts_with("no matches")
        || lower.starts_with("no files found")
        || lower.starts_with("no documents found")
        || lower.starts_with("nothing found")
        || lower.starts_with("0 results")
        || lower.starts_with("0 matches")
        || lower.contains("\n0 results")
        || lower.starts_with("found 0 ")
        || lower.contains("\nfound 0 ")
}

/// Thin wrapper around [`LoopGuard`] that canonicalizes provider tool-name
/// aliases and pairs each call with its appended `ToolResult` fingerprint
/// before delegating to the pure core policy.
#[derive(Debug, Default)]
pub(super) struct StagnationGuard {
    inner: LoopGuard,
}

impl StagnationGuard {
    /// Record one completed round: its calls and what running them appended to
    /// the transcript, one result per call in call order. Results that cannot
    /// be matched to the calls claim no repeat (`result_fingerprint: None`).
    pub(super) fn record_round(
        &mut self,
        calls: &[RoundCallObservation],
        appended: &[CompletionInput],
    ) -> LoopAction {
        let results: Vec<(&str, &str)> = appended
            .iter()
            .filter_map(|item| match item {
                CompletionInput::ToolResult { id, output } => Some((id.as_str(), output.as_str())),
                _ => None,
            })
            .collect();
        let aligned = results.len() == calls.len()
            && calls
                .iter()
                .zip(&results)
                .all(|(call, (id, _))| call.id == *id);

        let observed: Vec<ObservedCall<'_>> = calls
            .iter()
            .enumerate()
            .map(|(idx, call)| {
                let result_fingerprint = if aligned {
                    results
                        .get(idx)
                        .map(|(_, output)| fingerprint_output(output))
                } else {
                    None
                };
                ObservedCall {
                    tool: canonical_tool_name(&call.tool),
                    arguments: &call.arguments,
                    result_fingerprint,
                    outcome: call.outcome,
                    is_search: call.is_search,
                }
            })
            .collect();
        self.inner.record_round(&observed)
    }

    /// Notify the guard that earlier tool results were condensed into research
    /// notes: clears repeat fingerprints so recovering omitted detail never
    /// counts as a repeat, while keeping error/empty streaks intact.
    pub(super) fn on_condensation(&mut self) {
        self.inner.on_condensation();
    }

    /// Notify the guard that earlier tool results were masked or shed out of
    /// the prompt: clears repeat fingerprints so re-reading a masked stub
    /// never counts as a repeat, while keeping error/empty streaks intact.
    pub(super) fn on_results_masked(&mut self) {
        self.inner.on_results_masked();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn round(calls: &[(&str, Value, &str)]) -> (Vec<RoundCallObservation>, Vec<CompletionInput>) {
        calls
            .iter()
            .enumerate()
            .map(|(index, (name, arguments, output))| {
                let id = format!("call-{index}");
                (
                    RoundCallObservation {
                        id: id.clone(),
                        tool: (*name).into(),
                        arguments: arguments.clone(),
                        outcome: ToolOutcome::Progress,
                        is_search: is_search_like_tool(name),
                    },
                    CompletionInput::ToolResult {
                        id,
                        output: (*output).into(),
                    },
                )
            })
            .unzip()
    }

    fn record(guard: &mut StagnationGuard, calls: &[(&str, Value, &str)]) -> LoopAction {
        let (calls, results) = round(calls);
        guard.record_round(&calls, &results)
    }

    fn search(query: &str) -> Value {
        json!({ "query": query })
    }

    #[test]
    fn the_same_result_coming_back_to_the_limit_ends_the_research() {
        let mut guard = StagnationGuard::default();
        let same = [("web_search", search("bridge opening"), "Page A says 1932.")];

        assert_eq!(record(&mut guard, &same), LoopAction::Continue);
        assert!(matches!(record(&mut guard, &same), LoopAction::Steer(_)));
        assert_eq!(
            record(&mut guard, &same),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "web_search".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn a_repeated_call_that_brings_new_text_never_counts() {
        let mut guard = StagnationGuard::default();
        let read = json!({ "url": "https://pages.example/a" });
        for part in 1..=SAME_RESULT_LIMIT * 3 {
            let text = format!("Part {part} of page A.");
            assert_eq!(
                record(&mut guard, &[("fetch_url_content", read.clone(), &text)]),
                LoopAction::Continue,
                "part {part}"
            );
        }
    }

    #[test]
    fn the_same_answer_after_new_text_runs_out_counts() {
        let mut guard = StagnationGuard::default();
        let read = json!({ "url": "https://pages.example/a" });
        let ask = |text: &'static str| [("fetch_url_content", read.clone(), text)];

        assert_eq!(
            record(&mut guard, &ask("Page A, all of it.")),
            LoopAction::Continue
        );
        assert_eq!(
            record(&mut guard, &ask("Page A is already above.")),
            LoopAction::Continue
        );
        assert!(matches!(
            record(&mut guard, &ask("Page A is already above.")),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            record(&mut guard, &ask("Page A is already above.")),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "fetch_url_content".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn key_order_never_hides_a_repeat() {
        let mut guard = StagnationGuard::default();
        let first = json!({"b": 2, "a": {"y": true, "x": [{"q": 1, "p": 0}]}});
        let second = json!({"a": {"x": [{"p": 0, "q": 1}], "y": true}, "b": 2});

        assert_eq!(
            record(&mut guard, &[("web_search", first, "same")]),
            LoopAction::Continue
        );
        assert!(matches!(
            record(&mut guard, &[("web_search", second.clone(), "same")]),
            LoopAction::Steer(_)
        ));
        assert!(matches!(
            record(&mut guard, &[("web_search", second, "same")]),
            LoopAction::Stop(LoopStopReason::RepeatedResult { .. })
        ));
    }

    #[test]
    fn condensing_forgets_what_came_back_before() {
        let mut guard = StagnationGuard::default();
        let same = [("web_search", search("same"), "same result")];

        for _ in 0..SAME_RESULT_LIMIT - 1 {
            let _ = record(&mut guard, &same);
        }
        guard.on_condensation();
        assert_eq!(record(&mut guard, &same), LoopAction::Continue);
        assert!(matches!(record(&mut guard, &same), LoopAction::Steer(_)));
        assert!(matches!(
            record(&mut guard, &same),
            LoopAction::Stop(LoopStopReason::RepeatedResult { .. })
        ));
    }

    #[test]
    fn results_that_do_not_match_the_calls_claim_no_repeat() {
        let mut guard = StagnationGuard::default();
        let (calls, results) = round(&[("web_search", search("same"), "same result")]);
        let renamed = vec![CompletionInput::ToolResult {
            id: "someone-else".into(),
            output: "same result".into(),
        }];
        for _ in 0..SAME_RESULT_LIMIT * 2 {
            assert_eq!(guard.record_round(&calls, &[]), LoopAction::Continue);
            assert_eq!(guard.record_round(&calls, &renamed), LoopAction::Continue);
        }
        assert_eq!(
            guard.record_round(&calls, &results),
            LoopAction::Continue,
            "a first result"
        );
    }

    #[test]
    fn empty_search_output_classifier_recognizes_zero_hit_outputs() {
        assert!(is_empty_search_output("search_files", "No matches found."));
        assert!(is_empty_search_output("web_search", "0 results returned"));
        assert!(is_empty_search_output("find_files", "   "));
        assert!(is_empty_search_output("search_files", "Found 0 matches."));
        assert!(is_empty_search_output(
            "search_files",
            "Search complete\nFound 0 items."
        ));
        assert!(!is_empty_search_output(
            "search_files",
            "src/checker.rs:42: log::info!(\"found 0 errors in pass\");"
        ));
        assert!(!is_empty_search_output(
            "search_files",
            "src/lib.rs:10: fn foo()"
        ));
        assert!(!is_empty_search_output("read_file", "No results"));
    }
}
