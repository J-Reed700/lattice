//! Pure turn-scoped read-deduplication cache.
//!
//! Prevents models from burning rounds and context window re-reading identical
//! resources, subsumed line ranges, or canonical queries already present in the
//! active turn's transcript. Supports selective invalidation by `call_id` when
//! earlier tool results are condensed, masked, or shed.
//!
//! This module is domain-pure: caller adapters construct [`ReadDedupKey`]
//! values from their own tool schemas (line-range defaults, revision scopes,
//! path normalization) rather than hardcoding tool names inside `lattice-core`.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Typed deduplication key constructed by a caller adapter for one read call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadDedupKey {
    /// Inclusive 1-based line-range read on a logical `(tool, resource, scope)`
    /// target. A request `[start_line..=end_line]` is covered if an earlier
    /// unmasked call on the same target recorded `[prev_start..=prev_end]` with
    /// `prev_start <= start_line && prev_end >= end_line`.
    Range {
        tool: String,
        resource: String,
        scope: String,
        start_line: u32,
        end_line: u32,
    },
    /// Exact canonical read keyed by `(tool, optional display label,
    /// canonical_args)`.
    Exact {
        tool: String,
        label: Option<String>,
        canonical_args: String,
    },
}

/// Hit returned when an incoming read call is already covered by an earlier
/// live result in the same turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupHit {
    pub tool: String,
    pub notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RangeTarget {
    tool: String,
    resource: String,
    scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedRange {
    call_id: String,
    start_line: u32,
    end_line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ExactTarget {
    tool: String,
    canonical_args: String,
}

/// Turn-scoped read deduplication cache keyed by [`ReadDedupKey`].
#[derive(Debug, Default, Clone)]
pub struct ReadDedupCache {
    ranges: HashMap<RangeTarget, Vec<RecordedRange>>,
    exact: HashMap<ExactTarget, String>,
}

impl ReadDedupCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check whether `key` is already satisfied by a live result in the
    /// current turn's context.
    pub fn check(&self, key: &ReadDedupKey) -> Option<DedupHit> {
        match key {
            ReadDedupKey::Range {
                tool,
                resource,
                scope,
                start_line,
                end_line,
            } => {
                if *start_line == 0 || *end_line < *start_line {
                    return None;
                }
                let target = RangeTarget {
                    tool: tool.clone(),
                    resource: resource.clone(),
                    scope: scope.clone(),
                };
                let entries = self.ranges.get(&target)?;
                let covered = entries
                    .iter()
                    .find(|entry| entry.start_line <= *start_line && entry.end_line >= *end_line)?;
                let range_desc = format_range(covered.start_line, covered.end_line);
                let notice = format!(
                    "Not re-read: `{tool}` for `{resource}` ({range_desc}) was already returned earlier in this turn and is in your context above. Reuse that output or request a different line range or file."
                );
                Some(DedupHit {
                    tool: tool.clone(),
                    notice,
                })
            }
            ReadDedupKey::Exact {
                tool,
                label,
                canonical_args,
            } => {
                let target = ExactTarget {
                    tool: tool.clone(),
                    canonical_args: canonical_args.clone(),
                };
                if !self.exact.contains_key(&target) {
                    return None;
                }
                let suffix = label
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" on `{s}`"))
                    .unwrap_or_default();
                let notice = format!(
                    "Not re-run: `{tool}`{suffix} with the same arguments was already returned earlier in this turn and is in your context above. Reuse that result or change your query/path."
                );
                Some(DedupHit {
                    tool: tool.clone(),
                    notice,
                })
            }
        }
    }

    /// Record a successful read call's `(call_id, key)` so later duplicate or
    /// subsumed calls in the same turn hit the cache.
    ///
    /// For [`ReadDedupKey::Range`], callers may pass `covered_end_line` when
    /// the returned output was truncated before `end_line`; otherwise `None`
    /// records the full requested range.
    pub fn record(&mut self, call_id: &str, key: ReadDedupKey, covered_end_line: Option<u32>) {
        match key {
            ReadDedupKey::Range {
                tool,
                resource,
                scope,
                start_line,
                end_line,
            } => {
                if start_line == 0 || end_line < start_line {
                    return;
                }
                let actual_end = covered_end_line.unwrap_or(end_line).max(start_line);
                let target = RangeTarget {
                    tool,
                    resource,
                    scope,
                };
                let entries = self.ranges.entry(target).or_default();
                if !entries.iter().any(|existing| {
                    existing.start_line == start_line
                        && existing.end_line == actual_end
                        && existing.call_id == call_id
                }) {
                    entries.push(RecordedRange {
                        call_id: call_id.to_owned(),
                        start_line,
                        end_line: actual_end,
                    });
                }
            }
            ReadDedupKey::Exact {
                tool,
                canonical_args,
                ..
            } => {
                self.exact.insert(
                    ExactTarget {
                        tool,
                        canonical_args,
                    },
                    call_id.to_owned(),
                );
            }
        }
    }

    /// Evict cached entries whose backing tool results were condensed, masked,
    /// or shed out of the active prompt so the model can legitimately re-read
    /// them if needed.
    pub fn invalidate_results(&mut self, result_ids: &HashSet<String>) {
        if result_ids.is_empty() {
            return;
        }
        for entries in self.ranges.values_mut() {
            entries.retain(|entry| !result_ids.contains(&entry.call_id));
        }
        self.ranges.retain(|_, entries| !entries.is_empty());
        self.exact
            .retain(|_, call_id| !result_ids.contains(call_id));
    }

    /// Clear all cached entries.
    pub fn invalidate_all(&mut self) {
        self.ranges.clear();
        self.exact.clear();
    }
}

/// Recursively sorts JSON object keys and normalizes optional path/string
/// fields into a deterministic canonical JSON string for [`ReadDedupKey::Exact`].
pub fn canonical_json_args(obj: &Map<String, Value>) -> String {
    Value::Object(canonicalize_map(obj)).to_string()
}

/// Normalize a relative slash path (`./src/lib.rs/` -> `src/lib.rs`).
pub fn normalize_relative_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let without_dot = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    without_dot.trim_end_matches('/').to_owned()
}

/// Parse a positive/non-negative line number encoded as either a JSON integer
/// or a numeric string.
pub fn parse_u32_arg(value: &Value) -> Option<u32> {
    match value {
        Value::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}

fn canonicalize_map(obj: &Map<String, Value>) -> Map<String, Value> {
    let mut entries: Vec<(&String, &Value)> = obj.iter().collect();
    entries.sort_by_key(|(a, _)| *a);
    let mut sorted = Map::with_capacity(entries.len());
    for (k, v) in entries {
        let normalized = match (k.as_str(), v) {
            ("path", Value::String(s)) => Value::String(normalize_relative_path(s)),
            (_, Value::String(s)) => Value::String(s.trim().to_owned()),
            (_, Value::Object(inner)) => Value::Object(canonicalize_map(inner)),
            _ => v.clone(),
        };
        sorted.insert(k.clone(), normalized);
    }
    sorted
}

fn format_range(start: u32, end: u32) -> String {
    if start == 1 && end == u32::MAX {
        "full file".to_owned()
    } else if end == u32::MAX {
        format!("lines {start}-EOF")
    } else {
        format!("lines {start}-{end}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(tool: &str, resource: &str, scope: &str, start: u32, end: u32) -> ReadDedupKey {
        ReadDedupKey::Range {
            tool: tool.to_owned(),
            resource: resource.to_owned(),
            scope: scope.to_owned(),
            start_line: start,
            end_line: end,
        }
    }

    fn exact(tool: &str, label: Option<&str>, args: &Value) -> ReadDedupKey {
        let canonical_args = args
            .as_object()
            .map(canonical_json_args)
            .unwrap_or_else(|| args.to_string());
        ReadDedupKey::Exact {
            tool: tool.to_owned(),
            label: label.map(str::to_owned),
            canonical_args,
        }
    }

    #[test]
    fn deduplicates_exact_and_subsumed_ranges() {
        let mut cache = ReadDedupCache::new();
        let broad = range("read_tool", "src/main.rs", "", 1, 200);
        assert!(cache.check(&broad).is_none());

        cache.record("c1", broad, None);

        let sub = range("read_tool", "src/main.rs", "", 40, 120);
        let hit = cache.check(&sub);
        assert!(hit.is_some());
        if let Some(hit) = hit {
            assert!(hit.notice.contains("src/main.rs"), "{}", hit.notice);
            assert!(hit.notice.contains("lines 1-200"), "{}", hit.notice);
        }

        let extended = range("read_tool", "src/main.rs", "", 150, 260);
        assert!(cache.check(&extended).is_none());
    }

    #[test]
    fn truncated_range_records_only_covered_end_line() {
        let mut cache = ReadDedupCache::new();
        cache.record(
            "c1",
            range("read_tool", "src/big.rs", "", 1, u32::MAX),
            Some(150),
        );

        assert!(cache
            .check(&range("read_tool", "src/big.rs", "", 1, 150))
            .is_some());
        assert!(cache
            .check(&range("read_tool", "src/big.rs", "", 151, 300))
            .is_none());
    }

    #[test]
    fn isolates_scopes_such_as_base_and_head() {
        let mut cache = ReadDedupCache::new();
        let base = range("version_tool", "a.rs", "side=base", 1, 50);
        let head = range("version_tool", "a.rs", "side=head", 1, 50);
        cache.record("c1", base.clone(), None);

        assert!(cache.check(&base).is_some());
        assert!(cache.check(&head).is_none());
    }

    #[test]
    fn ignores_inverted_or_zero_start_ranges() {
        let mut cache = ReadDedupCache::new();
        cache.record("c1", range("read_tool", "a.rs", "", 100, 10), None);
        assert!(cache
            .check(&range("read_tool", "a.rs", "", 100, 10))
            .is_none());
        assert!(cache
            .check(&range("read_tool", "a.rs", "", 0, 10))
            .is_none());
    }

    #[test]
    fn deduplicates_exact_keys_and_invalidates_by_result_id() {
        let mut cache = ReadDedupCache::new();
        let f1 = range("read_tool", "a.rs", "", 1, 50);
        let f2 = range("read_tool", "b.rs", "", 1, 50);
        let search1 = exact(
            "search_tool",
            Some("src"),
            &json!({"query": "fn parse", "path": "./src/"}),
        );
        let search2 = exact(
            "search_tool",
            Some("src"),
            &json!({"path": "src", "query": " fn parse "}),
        );

        cache.record("c1", f1.clone(), None);
        cache.record("c2", f2.clone(), None);
        cache.record("c3", search1, None);

        assert!(cache.check(&search2).is_some());

        cache.invalidate_results(&HashSet::from(["c1".to_owned()]));
        assert!(cache.check(&f1).is_none());
        assert!(cache.check(&f2).is_some());
        assert!(cache.check(&search2).is_some());

        cache.invalidate_all();
        assert!(cache.check(&f2).is_none());
        assert!(cache.check(&search2).is_none());
    }

    #[test]
    fn parses_integer_and_string_encoded_u32_args() {
        assert_eq!(parse_u32_arg(&json!(42)), Some(42));
        assert_eq!(parse_u32_arg(&json!(" 42 ")), Some(42));
        assert_eq!(parse_u32_arg(&json!(-1)), None);
        assert_eq!(parse_u32_arg(&json!("abc")), None);
    }
}
