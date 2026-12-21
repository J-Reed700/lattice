//! Orthogonal tool-loop stagnation and error-streak guard.
//!
//! Tracks exact and normalized near-duplicate tool calls, consecutive
//! all-failed tool rounds, and consecutive all-empty search rounds. Emits a
//! mid-loop [`LoopAction::Steer`] notice at the warning threshold (default 2)
//! before escalating to [`LoopAction::Stop`] at the hard limit (default 3), and
//! survives mid-loop condensation without losing error streaks or blindly
//! wiping repetition history.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Default occurrence count that triggers a mid-loop steering notice.
pub const DEFAULT_WARN_AT: usize = 2;

/// Default occurrence count that forces transition to the answering round.
pub const DEFAULT_STOP_AT: usize = 3;

/// Default consecutive all-error rounds that trigger a steering notice.
pub const DEFAULT_ERROR_WARN_STREAK: usize = 2;

/// Default consecutive all-error rounds that stop the tool loop.
pub const DEFAULT_ERROR_STOP_STREAK: usize = 3;

/// Default consecutive all-empty-search rounds that trigger a steering notice.
pub const DEFAULT_EMPTY_WARN_STREAK: usize = 2;

/// Default consecutive all-empty-search rounds that stop the tool loop.
pub const DEFAULT_EMPTY_STOP_STREAK: usize = 3;

/// Outcome of a single executed tool call as observed by [`LoopGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolOutcome {
    /// Tool succeeded and returned non-empty substantive output.
    Succeeded,
    /// Tool succeeded (typically a search/list) but returned zero matches/items.
    Empty,
    /// Tool execution failed, was malformed, or returned an error.
    Failed,
}

/// One tool call observed in a completed round.
#[derive(Debug, Clone, Copy)]
pub struct ObservedCall<'a> {
    pub tool: &'a str,
    pub arguments: &'a Value,
    pub outcome: ToolOutcome,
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
    RepeatedCall { tool: String, occurrences: usize },
    ConsecutiveErrors { streak: usize },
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
            stop_at: DEFAULT_STOP_AT,
            error_warn_streak: DEFAULT_ERROR_WARN_STREAK,
            error_stop_streak: DEFAULT_ERROR_STOP_STREAK,
            empty_warn_streak: DEFAULT_EMPTY_WARN_STREAK,
            empty_stop_streak: DEFAULT_EMPTY_STOP_STREAK,
        }
    }
}

/// Normalized identity of a tool call for exact & near-duplicate detection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallSignature {
    tool: String,
    normalized_arguments: String,
}

impl CallSignature {
    fn from_observed(tool: &str, arguments: &Value) -> Self {
        let normalized_tool = tool.trim().to_ascii_lowercase();
        let canonical = normalize_json_for_dedup(&normalized_tool, arguments);
        Self {
            tool: normalized_tool,
            normalized_arguments: canonical.to_string(),
        }
    }
}

/// Stateful stagnation, error-streak, and empty-search guard for one turn.
#[derive(Debug, Clone)]
pub struct LoopGuard {
    config: LoopGuardConfig,
    counts: HashMap<CallSignature, usize>,
    warned_signatures: HashSet<CallSignature>,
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
            warned_signatures: HashSet::new(),
            consecutive_error_rounds: 0,
            consecutive_empty_rounds: 0,
        }
    }

    /// Record one completed round of tool calls and return the next policy
    /// action (`Continue`, `Steer`, or `Stop`).
    pub fn record_round(&mut self, calls: &[ObservedCall<'_>]) -> LoopAction {
        if calls.is_empty() {
            return LoopAction::Continue;
        }

        let all_failed = calls.iter().all(|call| call.outcome == ToolOutcome::Failed);
        let all_empty = calls
            .iter()
            .all(|call| call.outcome == ToolOutcome::Empty && is_search_like_tool(call.tool));

        if all_failed {
            self.consecutive_error_rounds = self.consecutive_error_rounds.saturating_add(1);
        } else {
            self.consecutive_error_rounds = 0;
        }

        if all_empty {
            self.consecutive_empty_rounds = self.consecutive_empty_rounds.saturating_add(1);
        } else {
            self.consecutive_empty_rounds = 0;
        }

        let mut all_previously_seen = true;
        let mut worst_stop: Option<(String, usize)> = None;
        let mut steer_candidate: Option<(CallSignature, usize)> = None;

        for call in calls {
            let sig = CallSignature::from_observed(call.tool, call.arguments);
            let count = self.counts.entry(sig.clone()).or_insert(0);
            if *count == 0 {
                all_previously_seen = false;
            }
            *count = count.saturating_add(1);
            let seen_count = *count;

            if seen_count >= self.config.stop_at
                && worst_stop
                    .as_ref()
                    .is_none_or(|(_, best)| seen_count > *best)
            {
                worst_stop = Some((sig.tool.clone(), seen_count));
            } else if seen_count >= self.config.warn_at
                && !self.warned_signatures.contains(&sig)
                && steer_candidate
                    .as_ref()
                    .is_none_or(|(_, best)| seen_count > *best)
            {
                steer_candidate = Some((sig, seen_count));
            }
        }

        // 1. Hard stop conditions (highest priority).
        if all_previously_seen {
            if let Some((tool, occurrences)) = worst_stop {
                return LoopAction::Stop(LoopStopReason::RepeatedCall { tool, occurrences });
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
        if all_previously_seen {
            if let Some((sig, occurrences)) = steer_candidate {
                self.warned_signatures.insert(sig.clone());
                return LoopAction::Steer(SteeringNotice {
                    tool: Some(sig.tool.clone()),
                    message: format!(
                        "Note: you have called `{}` with equivalent arguments {} times. Try a different query, path, or tool, or answer from what you already have.",
                        sig.tool, occurrences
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

    /// Called when mid-loop condensation summarizes earlier results.
    ///
    /// Unlike a blind `reset()`, this preserves consecutive error and empty
    /// streaks intact and decays previously seen counts by at most 1 (never
    /// erasing history completely), allowing one legitimate re-read of
    /// condensed detail without letting a doomed loop run forever.
    pub fn on_condensation(&mut self) {
        for count in self.counts.values_mut() {
            *count = count.saturating_sub(1);
        }
        self.counts.retain(|_, count| *count > 0);
        self.warned_signatures
            .retain(|sig| self.counts.contains_key(sig));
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

/// Heuristic classifier for whether a successful tool result carries no
/// matches / zero results (used for empty-search streak detection).
pub fn is_empty_search_output(tool: &str, output: &str) -> bool {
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

fn is_search_like_tool(tool: &str) -> bool {
    matches!(
        tool.trim().to_ascii_lowercase().as_str(),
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

/// Recursively sorts JSON object keys and normalizes whitespace/casing in
/// search query/pattern fields so near-duplicate calls collide cleanly.
fn normalize_json_for_dedup(tool: &str, value: &Value) -> Value {
    let search_tool = is_search_like_tool(tool);
    normalize_value(value, search_tool, None)
}

fn normalize_value(value: &Value, search_tool: bool, key: Option<&str>) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(a, _)| *a);
            let mut sorted = Map::with_capacity(entries.len());
            for (k, v) in entries {
                sorted.insert(k.clone(), normalize_value(v, search_tool, Some(k.as_str())));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| normalize_value(item, search_tool, None))
                .collect(),
        ),
        Value::String(s) => {
            let collapsed = collapse_whitespace(s);
            let is_query_key = matches!(key, Some("query" | "pattern"));
            if search_tool && is_query_key {
                Value::String(collapsed.to_ascii_lowercase())
            } else if matches!(key, Some("path")) {
                Value::String(normalize_path(&collapsed))
            } else {
                Value::String(collapsed)
            }
        }
        other => other.clone(),
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let without_dot = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    without_dot.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steers_at_occurrence_two_and_stops_at_three() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "Rust   DDD", "limit": 5});
        let near_dup = json!({"limit": 5, "query": "rust ddd"});

        let r1 = guard.record_round(&[ObservedCall {
            tool: "web_search",
            arguments: &args,
            outcome: ToolOutcome::Succeeded,
        }]);
        assert_eq!(r1, LoopAction::Continue);

        let r2 = guard.record_round(&[ObservedCall {
            tool: "web_search",
            arguments: &near_dup,
            outcome: ToolOutcome::Succeeded,
        }]);
        assert!(matches!(r2, LoopAction::Steer(ref n) if n.tool.as_deref() == Some("web_search")));

        let r3 = guard.record_round(&[ObservedCall {
            tool: "web_search",
            arguments: &args,
            outcome: ToolOutcome::Succeeded,
        }]);
        assert_eq!(
            r3,
            LoopAction::Stop(LoopStopReason::RepeatedCall {
                tool: "web_search".into(),
                occurrences: 3,
            })
        );
    }

    #[test]
    fn mixed_round_with_novel_call_does_not_trip() {
        let mut guard = LoopGuard::default();
        let repeated = json!({"path": "./src/lib.rs"});
        let novel = json!({"path": "src/main.rs"});

        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "read_file",
                arguments: &repeated,
                outcome: ToolOutcome::Succeeded,
            }]),
            LoopAction::Continue
        );
        assert_eq!(
            guard.record_round(&[
                ObservedCall {
                    tool: "read_file",
                    arguments: &repeated,
                    outcome: ToolOutcome::Succeeded,
                },
                ObservedCall {
                    tool: "read_file",
                    arguments: &novel,
                    outcome: ToolOutcome::Succeeded,
                },
            ]),
            LoopAction::Continue
        );
    }

    #[test]
    fn tracks_consecutive_error_rounds_and_resets_on_success() {
        let mut guard = LoopGuard::default();
        let a1 = json!({"path": "a.rs"});
        let a2 = json!({"path": "b.rs"});
        let a3 = json!({"path": "c.rs"});

        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "read_file",
                arguments: &a1,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[ObservedCall {
                tool: "read_file",
                arguments: &a2,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "read_file",
                arguments: &a3,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Stop(LoopStopReason::ConsecutiveErrors { streak: 3 })
        );

        let a4 = json!({"path": "d.rs"});
        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "read_file",
                arguments: &a4,
                outcome: ToolOutcome::Succeeded,
            }]),
            LoopAction::Continue
        );
        assert_eq!(guard.consecutive_error_rounds(), 0);
    }

    #[test]
    fn tracks_consecutive_empty_search_rounds() {
        let mut guard = LoopGuard::default();
        let q1 = json!({"query": "nonexistent_a"});
        let q2 = json!({"query": "nonexistent_b"});
        let q3 = json!({"query": "nonexistent_c"});

        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "search_files",
                arguments: &q1,
                outcome: ToolOutcome::Empty,
            }]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[ObservedCall {
                tool: "search_files",
                arguments: &q2,
                outcome: ToolOutcome::Empty,
            }]),
            LoopAction::Steer(_)
        ));
        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "search_files",
                arguments: &q3,
                outcome: ToolOutcome::Empty,
            }]),
            LoopAction::Stop(LoopStopReason::ConsecutiveEmptySearches { streak: 3 })
        );
    }

    #[test]
    fn survives_mid_loop_condensation_without_wiping_streaks_or_history() {
        let mut guard = LoopGuard::default();
        let args = json!({"query": "tokio runtime"});

        // Two failed identical calls -> streak=2, count=2
        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "web_search",
                arguments: &args,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Continue
        );
        assert!(matches!(
            guard.record_round(&[ObservedCall {
                tool: "web_search",
                arguments: &args,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Steer(_)
        ));

        guard.on_condensation();
        // Error streak is NOT wiped!
        assert_eq!(guard.consecutive_error_rounds(), 2);

        // Next failure stops immediately (streak 3) instead of starting over.
        let other = json!({"query": "another failing query"});
        assert_eq!(
            guard.record_round(&[ObservedCall {
                tool: "web_search",
                arguments: &other,
                outcome: ToolOutcome::Failed,
            }]),
            LoopAction::Stop(LoopStopReason::ConsecutiveErrors { streak: 3 })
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
        // Mid-line code matches containing "found 0 " must not false-positive.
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
