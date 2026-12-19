//! Detects when the tool loop is repeating identical calls without exploring
//! anything new, so the turn can transition cleanly to its answering round
//! instead of burning through the remaining round or time budget.

use super::call_labels::canonical_tool_name;
use super::RequestedCall;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// How many times the same canonical tool call may appear before a round made
/// up entirely of repeated calls transitions the turn to its answering round.
pub(super) const DEFAULT_IDENTICAL_CALL_LIMIT: usize = 3;

/// Canonical identity of a tool call: normalized tool name plus JSON arguments
/// with object keys sorted recursively so argument key order never hides a
/// duplicate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallSignature {
    tool: String,
    arguments: String,
}

impl CallSignature {
    fn from_call(call: &RequestedCall) -> Self {
        let canonical = canonical_json(&call.arguments);
        Self {
            tool: canonical_tool_name(&call.name).to_string(),
            arguments: canonical.to_string(),
        }
    }
}

/// The repeated call that tripped [`StagnationGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stagnation {
    pub(super) tool: String,
    pub(super) occurrences: usize,
}

/// Tracks canonical tool-call frequencies across rounds in a single turn.
///
/// A round trips the guard only when **every** call in that round was already
/// seen in an earlier round and at least one of them has reached `limit`
/// occurrences. A round that mixes a repeated call with a novel call is still
/// exploring and does not trip the guard.
#[derive(Debug)]
pub(super) struct StagnationGuard {
    limit: usize,
    counts: HashMap<CallSignature, usize>,
}

impl Default for StagnationGuard {
    fn default() -> Self {
        Self::new(DEFAULT_IDENTICAL_CALL_LIMIT)
    }
}

impl StagnationGuard {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(2),
            counts: HashMap::new(),
        }
    }

    /// Record the calls executed in one round and return [`Some`] if the round
    /// made no novel calls and repeated at least one call `limit` times.
    pub(super) fn record_round(&mut self, calls: &[RequestedCall]) -> Option<Stagnation> {
        if calls.is_empty() {
            return None;
        }

        let mut all_previously_seen = true;
        let mut worst: Option<Stagnation> = None;

        for call in calls {
            let sig = CallSignature::from_call(call);
            let count = self.counts.entry(sig.clone()).or_insert(0);
            if *count == 0 {
                all_previously_seen = false;
            }
            *count += 1;
            if *count >= self.limit
                && worst
                    .as_ref()
                    .is_none_or(|current| *count > current.occurrences)
            {
                worst = Some(Stagnation {
                    tool: sig.tool,
                    occurrences: *count,
                });
            }
        }

        all_previously_seen.then_some(worst).flatten()
    }

    /// Clear recorded counts after earlier tool results are condensed into
    /// research notes, since a later re-read may legitimately recover detail
    /// that was condensed away.
    pub(super) fn reset(&mut self) {
        self.counts.clear();
    }
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            let mut sorted = Map::with_capacity(entries.len());
            for (k, v) in entries {
                sorted.insert(k.clone(), canonical_json(v));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, arguments: Value) -> RequestedCall {
        RequestedCall {
            id: "call-1".into(),
            name: name.into(),
            arguments,
        }
    }

    #[test]
    fn trips_when_identical_call_reaches_limit_across_rounds() {
        let mut guard = StagnationGuard::default();
        let round = [call("web_search", json!({"query": "rust ddd", "limit": 5}))];

        assert_eq!(guard.record_round(&round), None);
        assert_eq!(guard.record_round(&round), None);
        assert_eq!(
            guard.record_round(&round),
            Some(Stagnation {
                tool: "web_search".into(),
                occurrences: 3,
            })
        );
    }

    #[test]
    fn canonicalizes_nested_json_key_order() {
        let mut guard = StagnationGuard::new(2);
        let first = [call(
            "web_search",
            json!({"b": 2, "a": {"y": true, "x": false}}),
        )];
        let second = [call(
            "web_search",
            json!({"a": {"x": false, "y": true}, "b": 2}),
        )];

        assert_eq!(guard.record_round(&first), None);
        assert_eq!(
            guard.record_round(&second),
            Some(Stagnation {
                tool: "web_search".into(),
                occurrences: 2,
            })
        );
    }

    #[test]
    fn mixed_round_with_novel_call_does_not_trip() {
        let mut guard = StagnationGuard::new(2);
        let repeated = call("web_search", json!({"query": "same"}));
        let novel = call("web_search", json!({"query": "different"}));

        assert_eq!(guard.record_round(std::slice::from_ref(&repeated)), None);
        assert_eq!(guard.record_round(&[repeated, novel]), None);
    }

    #[test]
    fn reset_clears_prior_counts() {
        let mut guard = StagnationGuard::new(2);
        let round = [call("web_search", json!({"query": "same"}))];

        assert_eq!(guard.record_round(&round), None);
        guard.reset();
        assert_eq!(guard.record_round(&round), None);
        assert!(guard.record_round(&round).is_some());
    }

    #[test]
    fn empty_round_never_trips() {
        let mut guard = StagnationGuard::new(2);
        assert_eq!(guard.record_round(&[]), None);
    }
}
