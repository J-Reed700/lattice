//! A model that makes the same call again and gets the same result back has
//! stopped making progress. Rather than spend the rounds and time left on
//! more of the same, the turn moves to its answering round.
//!
//! A repeat is judged by what came back, not only by what was asked: a page
//! asked for again without an offset carries on from the first part not yet
//! shown, so the same call brings new text and is still progress. Only the
//! same call bringing back the same result counts toward the limit.

use super::call_labels::canonical_tool_name;
use super::RequestedCall;
use lattice_core::application::ports::llm_port::CompletionInput;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// How many times one call may bring back the same result before a round
/// made of nothing but such repeats ends the research.
///
/// This is not a cap on what a turn may read: a call that brings anything new
/// never counts toward it, and the turn's own round, time and window limits
/// still apply. Three is the first result plus two identical returns. The
/// first repeat may be the model checking a result it lost track of; by the
/// second it has been shown the same result twice, and another round is one
/// more model call that cannot add anything the transcript does not already
/// hold.
pub(super) const SAME_RESULT_LIMIT: usize = 3;

/// One call as the model asked for it: its tool, canonically named, and its
/// arguments with every object's keys sorted, so key order never hides a
/// repeat.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallSignature {
    tool: String,
    arguments: String,
}

impl CallSignature {
    fn of(call: &RequestedCall) -> Self {
        let mut arguments = call.arguments.clone();
        arguments.sort_all_objects();
        Self {
            tool: canonical_tool_name(&call.name).to_string(),
            arguments: arguments.to_string(),
        }
    }
}

/// A result's text, kept as a hash: a result can be a whole page, and only
/// whether two are the same is asked of them.
fn fingerprint(output: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    output.hash(&mut hasher);
    hasher.finish()
}

/// The repeated call that ended the research.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stagnation {
    pub(super) tool: String,
    /// How many times the call has brought back this same result.
    pub(super) occurrences: usize,
}

/// What each call of one turn has brought back, round by round.
///
/// A round ends the research only when **every** call in it brought back a
/// result that same call had already brought back, and one of them has now
/// done so [`SAME_RESULT_LIMIT`] times. A round with any new result, from a
/// new call or from a repeated call that read on, is still exploring.
#[derive(Debug, Default)]
pub(super) struct StagnationGuard {
    counts: HashMap<(CallSignature, u64), usize>,
}

impl StagnationGuard {
    /// Record one round: its calls, and what running them appended to the
    /// transcript, one result per call in call order. Results that cannot be
    /// matched to the calls claim no repeat: the guard only ends research it
    /// can show went nowhere.
    pub(super) fn record_round(
        &mut self,
        calls: &[RequestedCall],
        appended: &[CompletionInput],
    ) -> Option<Stagnation> {
        let results: Vec<(&str, &str)> = appended
            .iter()
            .filter_map(|item| match item {
                CompletionInput::ToolResult { id, output } => Some((id.as_str(), output.as_str())),
                _ => None,
            })
            .collect();
        if results.len() != calls.len()
            || calls
                .iter()
                .zip(&results)
                .any(|(call, (id, _))| call.id != *id)
        {
            return None;
        }

        let mut all_repeats = true;
        let mut worst: Option<Stagnation> = None;
        for (call, (_, output)) in calls.iter().zip(results) {
            let count = self
                .counts
                .entry((CallSignature::of(call), fingerprint(output)))
                .or_insert(0);
            *count += 1;
            if *count == 1 {
                all_repeats = false;
            }
            if *count >= SAME_RESULT_LIMIT
                && worst
                    .as_ref()
                    .is_none_or(|current| *count > current.occurrences)
            {
                worst = Some(Stagnation {
                    tool: canonical_tool_name(&call.name).to_string(),
                    occurrences: *count,
                });
            }
        }

        all_repeats.then_some(worst).flatten()
    }

    /// Forget what came back before: earlier results were condensed into
    /// research notes, so asking again may recover detail the notes left out.
    pub(super) fn reset(&mut self) {
        self.counts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// One round: each call with the result it brought back.
    fn round(calls: &[(&str, Value, &str)]) -> (Vec<RequestedCall>, Vec<CompletionInput>) {
        calls
            .iter()
            .enumerate()
            .map(|(index, (name, arguments, output))| {
                let id = format!("call-{index}");
                (
                    RequestedCall {
                        id: id.clone(),
                        name: (*name).into(),
                        arguments: arguments.clone(),
                    },
                    CompletionInput::ToolResult {
                        id,
                        output: (*output).into(),
                    },
                )
            })
            .unzip()
    }

    fn record(guard: &mut StagnationGuard, calls: &[(&str, Value, &str)]) -> Option<Stagnation> {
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

        assert_eq!(record(&mut guard, &same), None);
        assert_eq!(record(&mut guard, &same), None);
        assert_eq!(
            record(&mut guard, &same),
            Some(Stagnation {
                tool: "web_search".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    /// A page asked for again without an offset carries on where the last
    /// part stopped: the same call, a new result each time.
    #[test]
    fn a_repeated_call_that_brings_new_text_never_counts() {
        let mut guard = StagnationGuard::default();
        let read = json!({ "url": "https://pages.example/a" });
        for part in 1..=SAME_RESULT_LIMIT * 3 {
            let text = format!("Part {part} of page A.");
            assert_eq!(
                record(&mut guard, &[("fetch_url_content", read.clone(), &text)]),
                None,
                "part {part}"
            );
        }
    }

    /// Once a page is read through, asking for it again gets the same
    /// notice back, and that counts.
    #[test]
    fn the_same_answer_after_new_text_runs_out_counts() {
        let mut guard = StagnationGuard::default();
        let read = json!({ "url": "https://pages.example/a" });
        let ask = |text: &'static str| [("fetch_url_content", read.clone(), text)];

        assert_eq!(record(&mut guard, &ask("Page A, all of it.")), None);
        assert_eq!(record(&mut guard, &ask("Page A is already above.")), None);
        assert_eq!(record(&mut guard, &ask("Page A is already above.")), None);
        assert_eq!(
            record(&mut guard, &ask("Page A is already above.")),
            Some(Stagnation {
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

        assert_eq!(record(&mut guard, &[("web_search", first, "same")]), None);
        assert_eq!(
            record(&mut guard, &[("web_search", second.clone(), "same")]),
            None
        );
        assert!(record(&mut guard, &[("web_search", second, "same")]).is_some());
    }

    #[test]
    fn a_round_with_a_new_result_does_not_end_the_research() {
        let mut guard = StagnationGuard::default();
        let repeated = ("web_search", search("same"), "same result");
        let novel = ("web_search", search("different"), "another result");

        for _ in 0..SAME_RESULT_LIMIT - 1 {
            assert_eq!(record(&mut guard, std::slice::from_ref(&repeated)), None);
        }
        assert_eq!(record(&mut guard, &[repeated, novel]), None);
    }

    #[test]
    fn condensing_forgets_what_came_back_before() {
        let mut guard = StagnationGuard::default();
        let same = [("web_search", search("same"), "same result")];

        for _ in 0..SAME_RESULT_LIMIT - 1 {
            assert_eq!(record(&mut guard, &same), None);
        }
        guard.reset();
        for _ in 0..SAME_RESULT_LIMIT - 1 {
            assert_eq!(record(&mut guard, &same), None);
        }
        assert!(record(&mut guard, &same).is_some());
    }

    #[test]
    fn an_empty_round_never_ends_the_research() {
        let mut guard = StagnationGuard::default();
        assert_eq!(guard.record_round(&[], &[]), None);
    }

    /// Results that do not line up with the calls cannot say which call
    /// repeated, so they claim nothing.
    #[test]
    fn results_that_do_not_match_the_calls_claim_no_repeat() {
        let mut guard = StagnationGuard::default();
        let (calls, results) = round(&[("web_search", search("same"), "same result")]);
        let renamed = vec![CompletionInput::ToolResult {
            id: "someone-else".into(),
            output: "same result".into(),
        }];
        for _ in 0..SAME_RESULT_LIMIT * 2 {
            assert_eq!(guard.record_round(&calls, &[]), None);
            assert_eq!(guard.record_round(&calls, &renamed), None);
        }
        assert_eq!(guard.record_round(&calls, &results), None, "a first result");
    }
}
