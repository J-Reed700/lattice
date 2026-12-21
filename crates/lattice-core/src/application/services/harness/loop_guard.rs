//! Orthogonal tool-loop stagnation, error-streak, and empty-search guard.
//!
//! A repeat is judged by **what came back**, not only by what was asked: a
//! paginated tool called again with the same arguments brings back new text
//! (a different `result_fingerprint`) and is still progress. Only the same
//! `(tool, exact_sorted_args, result_fingerprint)` returning identically
//! counts toward [`SAME_RESULT_LIMIT`].
//!
//! In addition, consecutive rounds where **every** call failed, or where
//! **every** search call returned empty, steer at occurrence 2 and transition
//! to answering at occurrence 3 with distinct stop reasons so the answering
//! round never blames the wrong cause.
//!
//! This module is domain-pure: tool-name canonicalization, search-tool
//! classification, and empty-result classification are supplied by the caller
//! adapter rather than hardcoded here.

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

/// Consecutive all-error rounds that trigger a mid-loop steering notice before
/// hard termination at [`DEFAULT_ERROR_STOP_STREAK`].
pub const DEFAULT_ERROR_WARN_STREAK: usize = 2;

/// Consecutive all-error rounds that end the tool loop: one initial failure,
/// one failed retry after recovery, and a third failure after the steering
/// hint at round 2.
pub const DEFAULT_ERROR_STOP_STREAK: usize = 3;

/// Consecutive all-empty search rounds that trigger a mid-loop steering notice
/// before hard termination at [`DEFAULT_EMPTY_STOP_STREAK`].
pub const DEFAULT_EMPTY_WARN_STREAK: usize = 2;

/// Consecutive all-empty search rounds that end the tool loop: two zero-hit
/// search rounds trigger a steering hint to broaden terms, and a third
/// consecutive zero-hit round ends research cleanly.
pub const DEFAULT_EMPTY_STOP_STREAK: usize = 3;

/// Outcome of a single executed tool call as classified by the caller adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutcome {
    /// Tool succeeded and returned substantive output.
    Progress,
    /// Tool succeeded (typically a search/discovery call) with zero matches.
    Empty,
    /// Tool execution failed, was malformed, or returned an error.
    Failed,
}

/// One tool call observed in a completed round.
#[derive(Debug, Clone, Copy)]
pub struct ObservedCall<'a> {
    /// Canonical tool name as resolved by the caller adapter.
    pub tool: &'a str,
    /// Exact JSON arguments requested by the model.
    pub arguments: &'a Value,
    /// Fingerprint of the tool result text appended for this call, or `None`
    /// when no matching result could be paired (unmatched calls claim no
    /// repeat).
    pub result_fingerprint: Option<u64>,
    /// Adapter-classified outcome of this call.
    pub outcome: ToolOutcome,
    /// Whether this call is a search/discovery tool eligible for consecutive
    /// empty-search tracking (classified by the caller adapter).
    pub is_search: bool,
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
    pub tool: Option<String>,
    pub message: String,
}

/// Why [`LoopGuard`] decided to stop the tool loop and move to answering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopStopReason {
    /// Every call in the round brought back a result that same call had already
    /// brought back, and at least one reached [`SAME_RESULT_LIMIT`].
    RepeatedResult { tool: String, occurrences: usize },
    /// Every call failed for `streak` consecutive rounds.
    ConsecutiveErrors { streak: usize },
    /// Every call was a search that returned empty for `streak` consecutive rounds.
    ConsecutiveEmptySearches { streak: usize },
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
    pub error_warn_streak: usize,
    pub error_stop_streak: usize,
    pub empty_warn_streak: usize,
    pub empty_stop_streak: usize,
}

impl Default for LoopGuardConfig {
    fn default() -> Self {
        Self {
            warn_at: DEFAULT_WARN_AT,
            stop_at: SAME_RESULT_LIMIT,
            error_warn_streak: DEFAULT_ERROR_WARN_STREAK,
            error_stop_streak: DEFAULT_ERROR_STOP_STREAK,
            empty_warn_streak: DEFAULT_EMPTY_WARN_STREAK,
            empty_stop_streak: DEFAULT_EMPTY_STOP_STREAK,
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

/// Stateful stagnation, error-streak, and empty-search guard for one turn.
#[derive(Debug, Clone)]
pub struct LoopGuard {
    config: LoopGuardConfig,
    /// Sightings of each `(CallSignature, result_fingerprint)` pair.
    counts: HashMap<(CallSignature, u64), usize>,
    /// Pairs that have already triggered a mid-loop steering hint.
    warned: HashSet<(CallSignature, u64)>,
    consecutive_error_rounds: usize,
    consecutive_empty_rounds: usize,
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
        config.error_warn_streak = config.error_warn_streak.max(1);
        config.error_stop_streak = config
            .error_stop_streak
            .max(config.error_warn_streak.saturating_add(1));
        config.empty_warn_streak = config.empty_warn_streak.max(1);
        config.empty_stop_streak = config
            .empty_stop_streak
            .max(config.empty_warn_streak.saturating_add(1));
        Self {
            config,
            counts: HashMap::new(),
            warned: HashSet::new(),
            consecutive_error_rounds: 0,
            consecutive_empty_rounds: 0,
        }
    }

    /// Record one completed round of tool calls and return the next policy
    /// action (`Continue`, `Steer`, or `Stop`).
    ///
    /// Repetition is only triggered when **every** call in the round produced a
    /// `(tool, exact_sorted_args, result_fingerprint)` already seen before. Any
    /// call that returns new text (different fingerprint) or whose result could
    /// not be matched (`result_fingerprint: None`) counts as novel progress.
    pub fn record_round(&mut self, calls: &[ObservedCall<'_>]) -> LoopAction {
        if calls.is_empty() {
            return LoopAction::Continue;
        }

        let all_failed = calls.iter().all(|call| call.outcome == ToolOutcome::Failed);
        let all_empty_search = calls
            .iter()
            .all(|call| call.outcome == ToolOutcome::Empty && call.is_search);

        if all_failed {
            self.consecutive_error_rounds = self.consecutive_error_rounds.saturating_add(1);
        } else {
            self.consecutive_error_rounds = 0;
        }

        if all_empty_search {
            self.consecutive_empty_rounds = self.consecutive_empty_rounds.saturating_add(1);
        } else {
            self.consecutive_empty_rounds = 0;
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

        // 1. Hard stop conditions (highest priority).
        if all_repeats {
            if let Some((tool, occurrences)) = worst_stop {
                return LoopAction::Stop(LoopStopReason::RepeatedResult { tool, occurrences });
            }
        }
        if self.consecutive_error_rounds >= self.config.error_stop_streak {
            return LoopAction::Stop(LoopStopReason::ConsecutiveErrors {
                streak: self.consecutive_error_rounds,
            });
        }
        if self.consecutive_empty_rounds >= self.config.empty_stop_streak {
            return LoopAction::Stop(LoopStopReason::ConsecutiveEmptySearches {
                streak: self.consecutive_empty_rounds,
            });
        }

        // 2. Mid-loop steering notices before hard stop.
        if all_repeats {
            if let Some((key, occurrences)) = steer_candidate {
                let tool = key.0.tool.clone();
                self.warned.insert(key);
                return LoopAction::Steer(SteeringNotice {
                    tool: Some(tool.clone()),
                    message: format!(
                        "Note: `{tool}` has returned the same result {occurrences} times with those arguments. Try a different query, path, or tool, or answer from what you already have."
                    ),
                });
            }
        }
        if self.consecutive_error_rounds == self.config.error_warn_streak {
            return LoopAction::Steer(SteeringNotice {
                tool: None,
                message: format!(
                    "Note: the last {} tool rounds all failed. Change your approach or arguments, or answer from what you already know.",
                    self.consecutive_error_rounds
                ),
            });
        }
        if self.consecutive_empty_rounds == self.config.empty_warn_streak {
            return LoopAction::Steer(SteeringNotice {
                tool: None,
                message: format!(
                    "Note: the last {} search rounds returned no matches. Broaden or change your search terms, inspect a different path, or answer from what you have.",
                    self.consecutive_empty_rounds
                ),
            });
        }

        LoopAction::Continue
    }

    /// Forget previously seen result fingerprints after mid-loop condensation
    /// into research notes so asking again to recover detail the notes omitted
    /// is never falsely counted as a repeat, while keeping consecutive error
    /// and empty-search streaks intact.
    pub fn on_condensation(&mut self) {
        self.counts.clear();
        self.warned.clear();
    }

    /// Forget previously seen result fingerprints after earlier tool results
    /// were masked or shed out of the prompt, so re-reading a masked result is
    /// never falsely counted as a repeat, while preserving error/empty streaks.
    pub fn on_results_masked(&mut self) {
        self.counts.clear();
        self.warned.clear();
    }

    /// Current consecutive all-error round streak.
    pub fn consecutive_error_rounds(&self) -> usize {
        self.consecutive_error_rounds
    }

    /// Current consecutive all-empty search round streak.
    pub fn consecutive_empty_rounds(&self) -> usize {
        self.consecutive_empty_rounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obs<'a>(
        tool: &'a str,
        arguments: &'a Value,
        output: &str,
        outcome: ToolOutcome,
        is_search: bool,
    ) -> ObservedCall<'a> {
        ObservedCall {
            tool,
            arguments,
            result_fingerprint: Some(fingerprint_output(output)),
            outcome,
            is_search,
        }
    }

    #[test]
    fn identical_call_and_result_steers_at_two_and_stops_at_same_result_limit() {
        let mut guard = LoopGuard::default();
        let a1 = json!({"b": 2, "a": {"y": true, "x": [{"q": 1, "p": 0}]}});
        let a2 = json!({"a": {"x": [{"p": 0, "q": 1}], "y": true}, "b": 2});

        assert_eq!(
            guard.record_round(&[obs(
                "search_tool",
                &a1,
                "Page A says 1932.",
                ToolOutcome::Progress,
                true,
            )]),
            LoopAction::Continue
        );

        let r2 = guard.record_round(&[obs(
            "search_tool",
            &a2,
            "Page A says 1932.",
            ToolOutcome::Progress,
            true,
        )]);
        assert!(matches!(
            r2,
            LoopAction::Steer(ref n) if n.tool.as_deref() == Some("search_tool")
        ));

        let r3 = guard.record_round(&[obs(
            "search_tool",
            &a1,
            "Page A says 1932.",
            ToolOutcome::Progress,
            true,
        )]);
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
            let payload = format!("Part {part} of page A.");
            assert_eq!(
                guard.record_round(&[obs(
                    "fetch_tool",
                    &args,
                    &payload,
                    ToolOutcome::Progress,
                    false,
                )]),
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
            guard.record_round(&[obs(
                "fetch_tool",
                &args,
                "Page A, all of it.",
                ToolOutcome::Progress,
                false,
            )]),
            LoopAction::Continue
        );
        assert_eq!(
            guard.record_round(&[obs(
                "fetch_tool",
                &args,
                "Page A is already above.",
                ToolOutcome::Progress,
                false,
            )]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs(
                "fetch_tool",
                &args,
                "Page A is already above.",
                ToolOutcome::Progress,
                false,
            )]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[obs(
                "fetch_tool",
                &args,
                "Page A is already above.",
                ToolOutcome::Progress,
                false,
            )]),
            LoopAction::Stop(LoopStopReason::RepeatedResult {
                tool: "fetch_tool".into(),
                occurrences: SAME_RESULT_LIMIT,
            })
        );
    }

    #[test]
    fn case_and_whitespace_sensitive_arguments_never_collide() {
        let mut guard = LoopGuard::default();
        let upper = json!({"pattern": "FooBar"});
        let lower = json!({"pattern": "foobar"});
        let spaced = json!({"pattern": "Foo  Bar"});

        for args in [&upper, &lower, &spaced] {
            assert_eq!(
                guard.record_round(&[obs(
                    "grep_tool",
                    args,
                    "same output",
                    ToolOutcome::Progress,
                    true,
                )]),
                LoopAction::Continue
            );
        }
    }

    #[test]
    fn unmatched_results_with_none_fingerprint_claim_no_repeat() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "same"});

        for _ in 0..(SAME_RESULT_LIMIT * 2) {
            assert_eq!(
                guard.record_round(&[ObservedCall {
                    tool: "search_tool",
                    arguments: &args,
                    result_fingerprint: None,
                    outcome: ToolOutcome::Progress,
                    is_search: true,
                }]),
                LoopAction::Continue
            );
        }
        assert_eq!(
            guard.record_round(&[obs(
                "search_tool",
                &args,
                "same result",
                ToolOutcome::Progress,
                true,
            )]),
            LoopAction::Continue
        );
    }

    #[test]
    fn mixed_round_with_one_novel_result_does_not_trip() {
        let mut guard = LoopGuard::default();
        let repeated = json!({"query": "same"});
        let novel = json!({"query": "different"});

        for _ in 0..(SAME_RESULT_LIMIT - 1) {
            let _ = guard.record_round(&[obs(
                "search_tool",
                &repeated,
                "same result",
                ToolOutcome::Progress,
                true,
            )]);
        }
        assert_eq!(
            guard.record_round(&[
                obs(
                    "search_tool",
                    &repeated,
                    "same result",
                    ToolOutcome::Progress,
                    true,
                ),
                obs(
                    "search_tool",
                    &novel,
                    "another result",
                    ToolOutcome::Progress,
                    true,
                ),
            ]),
            LoopAction::Continue
        );
    }

    #[test]
    fn tracks_consecutive_error_rounds_and_resets_on_progress() {
        let mut guard = LoopGuard::default();
        let a1 = json!({"path": "a.rs"});
        let a2 = json!({"path": "b.rs"});
        let a3 = json!({"path": "c.rs"});

        assert_eq!(
            guard.record_round(&[obs("read_tool", &a1, "err1", ToolOutcome::Failed, false)]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("read_tool", &a2, "err2", ToolOutcome::Failed, false)]),
            LoopAction::Steer(ref n) if n.tool.is_none()
        ));
        assert_eq!(
            guard.record_round(&[obs("read_tool", &a3, "err3", ToolOutcome::Failed, false)]),
            LoopAction::Stop(LoopStopReason::ConsecutiveErrors { streak: 3 })
        );

        let a4 = json!({"path": "d.rs"});
        assert_eq!(
            guard.record_round(&[obs("read_tool", &a4, "ok", ToolOutcome::Progress, false)]),
            LoopAction::Continue
        );
        assert_eq!(guard.consecutive_error_rounds(), 0);
    }

    #[test]
    fn tracks_consecutive_empty_search_rounds_and_ignores_non_search_empty() {
        let mut guard = LoopGuard::default();
        let q1 = json!({"query": "missing_a"});
        let q2 = json!({"query": "missing_b"});
        let q3 = json!({"query": "missing_c"});

        // Non-search empty output must not count toward empty-search streak.
        for i in 0..4 {
            let distinct = json!({"path": format!("empty_{i}.txt")});
            assert_eq!(
                guard.record_round(&[obs("other_tool", &distinct, "", ToolOutcome::Empty, false)]),
                LoopAction::Continue
            );
        }
        assert_eq!(guard.consecutive_empty_rounds(), 0);

        assert_eq!(
            guard.record_round(&[obs("search_tool", &q1, "e1", ToolOutcome::Empty, true)]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[obs("search_tool", &q2, "e2", ToolOutcome::Empty, true)]),
            LoopAction::Steer(ref n) if n.tool.is_none()
        ));
        assert_eq!(
            guard.record_round(&[obs("search_tool", &q3, "e3", ToolOutcome::Empty, true)]),
            LoopAction::Stop(LoopStopReason::ConsecutiveEmptySearches { streak: 3 })
        );
    }

    #[test]
    fn condensation_and_masking_forget_result_repeats_but_keep_error_streaks() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "same"});

        for _ in 0..(SAME_RESULT_LIMIT - 1) {
            let _ = guard.record_round(&[obs(
                "search_tool",
                &args,
                "same result",
                ToolOutcome::Failed,
                true,
            )]);
        }
        assert_eq!(guard.consecutive_error_rounds(), 2);

        // Condensation clears repeat fingerprints (allowing re-reads of
        // condensed detail) while preserving the consecutive error streak.
        guard.on_condensation();
        assert_eq!(guard.consecutive_error_rounds(), 2);

        // Next failure stops immediately on ConsecutiveErrors (streak 3).
        let other = json!({"query": "another failing query"});
        assert_eq!(
            guard.record_round(&[obs(
                "search_tool",
                &other,
                "still failing",
                ToolOutcome::Failed,
                true,
            )]),
            LoopAction::Stop(LoopStopReason::ConsecutiveErrors { streak: 3 })
        );

        // And after masking, re-reading a previously seen result starts fresh.
        let mut repeat_guard = LoopGuard::default();
        for _ in 0..(SAME_RESULT_LIMIT - 1) {
            let _ = repeat_guard.record_round(&[obs(
                "read_tool",
                &args,
                "body",
                ToolOutcome::Progress,
                false,
            )]);
        }
        repeat_guard.on_results_masked();
        assert_eq!(
            repeat_guard.record_round(&[obs(
                "read_tool",
                &args,
                "body",
                ToolOutcome::Progress,
                false,
            )]),
            LoopAction::Continue
        );
    }
}
