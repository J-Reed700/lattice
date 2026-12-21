//! Orthogonal tool-loop stagnation guard.
//!
//! A repeat is judged by **what came back**, not only by what was asked: a
//! paginated tool called again with the same arguments brings back new text
//! (a different `result_fingerprint`) and is still progress. Only the same
//! `(tool, exact_sorted_args, result_fingerprint)` returning identically
//! counts toward [`SAME_RESULT_LIMIT`].
//!
//! A model trying *novel* calls (different queries, patterns, or paths) is
//! never cut off by this guard even if earlier attempts failed or returned no
//! matches: exploring new hypotheses is genuine progress.
//!
//! This module is domain-pure: tool-name canonicalization is supplied by the
//! caller adapter rather than hardcoded here.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// How many times one call may bring back the exact same result before a round
/// made of nothing but such repeats ends the research.
///
/// Three is the first result plus two identical returns: the first repeat may
/// be the model re-checking a result it lost track of; by the second identical
/// return it has been shown the exact same payload twice and another round
/// cannot add anything the transcript does not already hold.
pub const SAME_RESULT_LIMIT: usize = 3;

/// Occurrence count of an identical `(call, result)` pair that emits a
/// mid-loop steering notice before hard termination at [`SAME_RESULT_LIMIT`].
///
/// Two is the first identical repeat — one round before the hard stop, giving
/// the model one chance to pivot its query, path, or tool.
pub const DEFAULT_WARN_AT: usize = 2;

/// Outcome of a single executed tool call (used by cross-turn work summaries).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutcome {
    /// Tool succeeded.
    Progress,
    /// Tool execution failed, was malformed, or returned an error.
    Failed,
}

/// One tool call observed in a completed round.
#[derive(Debug, Clone, Copy)]
pub struct ObservedCall<'a> {
    /// Tool-call ID paired with this call's `ToolResult`, used for targeted
    /// forgetting when specific results are masked or shed.
    pub result_id: &'a str,
    /// Canonical tool name as resolved by the caller adapter.
    pub tool: &'a str,
    /// Exact JSON arguments requested by the model.
    pub arguments: &'a Value,
    /// Fingerprint of the tool result text appended for this call, or `None`
    /// when no matching result could be paired (unmatched calls claim no
    /// repeat).
    pub result_fingerprint: Option<u64>,
}

/// Hash a tool result's exact text into a compact 64-bit fingerprint.
///
/// A result can be a whole page or file, and the guard only asks whether two
/// results are identical.
pub fn fingerprint_output(output: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    output.hash(&mut hasher);
    hasher.finish()
}

/// Steering notice injected into the loop before hard termination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteeringNotice {
    pub tool: String,
    pub message: String,
}

/// Why [`LoopGuard`] decided to stop the tool loop and move to answering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopStopReason {
    /// Every call in the round brought back a result that same call had already
    /// brought back, and at least one reached [`SAME_RESULT_LIMIT`].
    RepeatedResult { tool: String, occurrences: usize },
}

/// Decision returned by [`LoopGuard::record_round`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopAction {
    Continue,
    Steer(SteeringNotice),
    Stop(LoopStopReason),
}

/// Configuration thresholds for [`LoopGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopGuardConfig {
    pub warn_at: usize,
    pub stop_at: usize,
}

impl Default for LoopGuardConfig {
    fn default() -> Self {
        Self {
            warn_at: DEFAULT_WARN_AT,
            stop_at: SAME_RESULT_LIMIT,
        }
    }
}

/// One call as the model asked for it: its canonical tool name and its exact
/// arguments with every JSON object's keys sorted recursively, so key order
/// never hides a repeat while case-sensitive and whitespace-sensitive values
/// (such as code search patterns) stay exact.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallSignature {
    tool: String,
    arguments: String,
}

impl CallSignature {
    fn from_observed(tool: &str, arguments: &Value) -> Self {
        let mut sorted = arguments.clone();
        sorted.sort_all_objects();
        Self {
            tool: tool.to_owned(),
            arguments: sorted.to_string(),
        }
    }
}

/// Stateful repeated-result stagnation guard for one turn.
#[derive(Debug, Clone)]
pub struct LoopGuard {
    config: LoopGuardConfig,
    /// Sightings of each `(CallSignature, result_fingerprint)` pair.
    counts: HashMap<(CallSignature, u64), usize>,
    /// Pairs that have already triggered a mid-loop steering hint.
    warned: HashSet<(CallSignature, u64)>,
    /// Mapping from `result_id` to all counted `(CallSignature, fingerprint)`
    /// entries recorded under that ID, so masking or shedding specific results
    /// forgets ONLY those entries even if a provider reuses a tool-call ID.
    by_result_id: HashMap<String, Vec<(CallSignature, u64)>>,
}

impl Default for LoopGuard {
    fn default() -> Self {
        Self::new(LoopGuardConfig::default())
    }
}

impl LoopGuard {
    pub fn new(mut config: LoopGuardConfig) -> Self {
        config.warn_at = config.warn_at.max(2);
        config.stop_at = config.stop_at.max(config.warn_at.saturating_add(1));
        Self {
            config,
            counts: HashMap::new(),
            warned: HashSet::new(),
            by_result_id: HashMap::new(),
        }
    }

    /// Record one completed round of tool calls and return the next policy
    /// action (`Continue`, `Steer`, or `Stop`).
    ///
    /// Repetition triggers ONLY when **every** call in the round produced a
    /// `(tool, exact_sorted_args, result_fingerprint)` already seen before.
    /// Any call that returns new text (different fingerprint) or whose result
    /// could not be matched (`result_fingerprint: None`) counts as novel
    /// progress.
    pub fn record_round(&mut self, calls: &[ObservedCall<'_>]) -> LoopAction {
        if calls.is_empty() {
            return LoopAction::Continue;
        }

        let mut all_repeats = true;
        let mut worst_stop: Option<(String, usize)> = None;
        let mut steer_candidate: Option<((CallSignature, u64), usize)> = None;

        for call in calls {
            let Some(fp) = call.result_fingerprint else {
                // Results that cannot be paired with their calls claim no repeat.
                all_repeats = false;
                continue;
            };
            let key = (CallSignature::from_observed(call.tool, call.arguments), fp);
            let count = self.counts.entry(key.clone()).or_insert(0);
            *count = count.saturating_add(1);
            let seen_count = *count;
            if !call.result_id.is_empty() {
                self.by_result_id
                    .entry(call.result_id.to_owned())
                    .or_default()
                    .push(key.clone());
            }
            if seen_count == 1 {
                all_repeats = false;
            }
            if seen_count >= self.config.stop_at
                && worst_stop
                    .as_ref()
                    .is_none_or(|(_, best)| seen_count > *best)
            {
                worst_stop = Some((key.0.tool.clone(), seen_count));
            } else if seen_count >= self.config.warn_at
                && !self.warned.contains(&key)
                && steer_candidate
                    .as_ref()
                    .is_none_or(|(_, best)| seen_count > *best)
            {
                steer_candidate = Some((key, seen_count));
            }
        }

        if all_repeats {
            if let Some((tool, occurrences)) = worst_stop {
                return LoopAction::Stop(LoopStopReason::RepeatedResult { tool, occurrences });
            }
            if let Some((key, occurrences)) = steer_candidate {
                let tool = key.0.tool.clone();
                self.warned.insert(key);
                return LoopAction::Steer(SteeringNotice {
                    tool: tool.clone(),
                    message: format!(
                        "Note: `{tool}` has returned the same result {occurrences} times with those arguments. Try a different query, path, or tool, or answer from what you already have."
                    ),
                });
            }
        }

        LoopAction::Continue
    }

    /// Forget previously seen result fingerprints after mid-loop condensation
    /// replaced the loop's earlier results with research notes, so asking
    /// again to recover detail the notes omitted is never counted as a repeat.
    pub fn on_condensation(&mut self) {
        self.counts.clear();
        self.warned.clear();
        self.by_result_id.clear();
    }

    /// Forget ONLY the specific `masked_ids` whose tool results were masked or
    /// shed out of the prompt, leaving repeat counts for all unmasked results
    /// intact (including when a provider reused a tool-call ID across rounds).
    pub fn on_results_masked(&mut self, masked_ids: &HashSet<String>) {
        for id in masked_ids {
            if let Some(keys) = self.by_result_id.remove(id) {
                for key in keys {
                    if let Some(count) = self.counts.get_mut(&key) {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            self.counts.remove(&key);
                        }
                    }
                    self.warned.remove(&key);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obs<'a>(
        result_id: &'a str,
        tool: &'a str,
        arguments: &'a Value,
        output: &str,
    ) -> ObservedCall<'a> {
        ObservedCall {
            result_id,
            tool,
            arguments,
            result_fingerprint: Some(fingerprint_output(output)),
        }
    }

    #[test]
    fn identical_call_and_result_steers_at_two_and_stops_at_same_result_limit() {
        let mut guard = LoopGuard::default();
        let a1 = json!({"b": 2, "a": {"y": true, "x": [{"q": 1, "p": 0}]}});
        let a2 = json!({"a": {"x": [{"p": 0, "q": 1}], "y": true}, "b": 2});

        assert_eq!(
            guard.record_round(&[obs("c1", "search_tool", &a1, "Page A says 1932.")]),
            LoopAction::Continue
        );

        let r2 = guard.record_round(&[obs("c2", "search_tool", &a2, "Page A says 1932.")]);
        assert!(matches!(
            r2,
            LoopAction::Steer(ref n) if n.tool == "search_tool"
        ));

        let r3 = guard.record_round(&[obs("c3", "search_tool", &a1, "Page A says 1932.")]);
        assert_eq!(
            r3,
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "search_tool".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn repeated_call_returning_new_paginated_text_never_counts_as_repeat() {
        let mut guard = LoopGuard::default();
        let args = json!({"url": "https://pages.example/a"});

        for part in 1..=(SAME_RESULT_LIMIT * 3) {
            let id = format!("c{part}");
            let payload = format!("Part {part} of page A.");
            assert_eq!(
                guard.record_round(&[obs(&id, "fetch_tool", &args, &payload)]),
                LoopAction::Continue,
                "paginated part {part} must never steer or stop"
            );
        }
    }

    #[test]
    fn identical_notice_after_paginated_reads_exhaust_does_stop_at_limit() {
        let mut guard = LoopGuard::default();
        let args = json!({"url": "https://pages.example/a"});

        assert_eq!(
            guard.record_round(&[obs("c1", "fetch_tool", &args, "Page A, all of it.")]),
            LoopAction::Continue
        );
        assert_eq!(
            guard.record_round(&[obs("c2", "fetch_tool", &args, "Page A is already above.")]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("c3", "fetch_tool", &args, "Page A is already above.")]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[obs("c4", "fetch_tool", &args, "Page A is already above.")]),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "fetch_tool".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn novel_calls_returning_errors_or_empty_never_stop_the_loop() {
        let mut guard = LoopGuard::default();
        for idx in 0..6 {
            let id = format!("c{idx}");
            let args = json!({"pattern": format!("symbol_{idx}")});
            assert_eq!(
                guard.record_round(&[obs(&id, "search_files", &args, "No matches found.")]),
                LoopAction::Continue,
                "novel query {idx} must never stop the turn"
            );
        }
    }

    #[test]
    fn case_and_whitespace_sensitive_arguments_never_collide() {
        let mut guard = LoopGuard::default();
        let upper = json!({"pattern": "FooBar"});
        let lower = json!({"pattern": "foobar"});
        let spaced = json!({"pattern": "Foo  Bar"});

        for (idx, args) in [&upper, &lower, &spaced].into_iter().enumerate() {
            let id = format!("c{idx}");
            assert_eq!(
                guard.record_round(&[obs(&id, "grep_tool", args, "same output")]),
                LoopAction::Continue
            );
        }
    }

    #[test]
    fn unmatched_results_with_none_fingerprint_claim_no_repeat() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "same"});

        for idx in 0..(SAME_RESULT_LIMIT * 2) {
            let id = format!("u{idx}");
            assert_eq!(
                guard.record_round(&[ObservedCall {
                    result_id: &id,
                    tool: "search_tool",
                    arguments: &args,
                    result_fingerprint: None,
                }]),
                LoopAction::Continue
            );
        }
        assert_eq!(
            guard.record_round(&[obs("c1", "search_tool", &args, "same result")]),
            LoopAction::Continue
        );
    }

    #[test]
    fn mixed_round_with_one_novel_result_does_not_trip() {
        let mut guard = LoopGuard::default();
        let repeated = json!({"query": "same"});
        let novel = json!({"query": "different"});

        for idx in 0..(SAME_RESULT_LIMIT - 1) {
            let id = format!("r{idx}");
            let _ = guard.record_round(&[obs(&id, "search_tool", &repeated, "same result")]);
        }
        assert_eq!(
            guard.record_round(&[
                obs("r2", "search_tool", &repeated, "same result"),
                obs("n1", "search_tool", &novel, "another result"),
            ]),
            LoopAction::Continue
        );
    }

    #[test]
    fn on_results_masked_forgets_only_masked_ids_and_keeps_unmasked_counts_intact() {
        let mut guard = LoopGuard::default();
        let masked_args = json!({"path": "old.rs"});
        let unmasked_args = json!({"query": "stuck"});

        // Both calls seen twice (occurrence 2 -> steering).
        assert_eq!(
            guard.record_round(&[obs("m1", "read_file", &masked_args, "old body")]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("m2", "read_file", &masked_args, "old body")]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[obs("u1", "search_tool", &unmasked_args, "stuck result")]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("u2", "search_tool", &unmasked_args, "stuck result")]),
            LoopAction::Steer(_)
        ));

        // Mask ONLY m1 and m2: masked_args drops to 0 while unmasked_args stays at 2!
        guard.on_results_masked(&HashSet::from(["m1".to_owned(), "m2".to_owned()]));

        // Re-reading masked_args is treated as a fresh 1st sighting (Continue).
        assert_eq!(
            guard.record_round(&[obs("m3", "read_file", &masked_args, "old body")]),
            LoopAction::Continue
        );

        // Repeating unmasked_args hits occurrence 3 and STOPS immediately!
        assert_eq!(
            guard.record_round(&[obs("u3", "search_tool", &unmasked_args, "stuck result")]),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "search_tool".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn duplicate_provider_result_ids_forget_all_entries_when_masked() {
        let mut guard = LoopGuard::default();
        let first = json!({"path": "first.rs"});
        let second = json!({"path": "second.rs"});

        // Provider reuses the same call ID "call_1" on two different calls.
        assert_eq!(
            guard.record_round(&[obs("call_1", "read_file", &first, "first body")]),
            LoopAction::Continue
        );
        assert_eq!(
            guard.record_round(&[obs("call_1", "read_file", &second, "second body")]),
            LoopAction::Continue
        );

        // Masking "call_1" forgets BOTH recorded entries so re-reading the
        // masked first file starts fresh instead of steering as a repeat.
        guard.on_results_masked(&HashSet::from(["call_1".to_owned()]));
        assert_eq!(
            guard.record_round(&[obs("call_2", "read_file", &first, "first body")]),
            LoopAction::Continue
        );
        assert_eq!(
            guard.record_round(&[obs("call_3", "read_file", &second, "second body")]),
            LoopAction::Continue
        );
    }

    #[test]
    fn condensation_forgets_all_previous_result_fingerprints() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "same"});

        for idx in 0..(SAME_RESULT_LIMIT - 1) {
            let id = format!("c{idx}");
            let _ = guard.record_round(&[obs(&id, "search_tool", &args, "same result")]);
        }
        guard.on_condensation();
        assert_eq!(
            guard.record_round(&[obs("c2", "search_tool", &args, "same result")]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("c3", "search_tool", &args, "same result")]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[obs("c4", "search_tool", &args, "same result")]),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "search_tool".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }
}
