//! Pure read-deduplication cache for Explorer and Git Review tools.
//!
//! Prevents models from burning rounds and context window re-reading identical
//! files, subsumed line ranges, directory listings, diffs, or blame spans
//! already present in the current turn's transcript. Supports selective
//! invalidation when tool results are masked, condensed, or shed, as well as
//! path-level invalidation on file mutations.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Explorer & Git Review tools covered by [`ReadDedupCache`].
pub const DEDUP_TOOLS: [&str; 8] = [
    "read_file",
    "search_files",
    "list_directory",
    "find_files",
    "search_folder",
    "review_diff",
    "read_version",
    "blame_lines",
];

/// Hit returned when an incoming read call is already covered by an earlier
/// unmasked result in the same turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupHit {
    pub tool: String,
    pub notice: String,
}

/// Normalized target for a range-based read (`read_file`, `read_version`,
/// `blame_lines`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RangeTarget {
    tool: String,
    path: String,
    scope: String,
}

/// Inclusive 1-based line interval recorded from a previous tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedRange {
    call_id: String,
    start_line: u32,
    end_line: u32,
}

/// Exact canonical key for non-range reads (`search_files`, `list_directory`,
/// `find_files`, `search_folder`, `review_diff`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ExactKey {
    tool: String,
    path: Option<String>,
    canonical_args: String,
}

/// Turn-scoped read deduplication cache for Explorer & Git Review tools.
#[derive(Debug, Default, Clone)]
pub struct ReadDedupCache {
    ranges: HashMap<RangeTarget, Vec<RecordedRange>>,
    exact: HashMap<ExactKey, String>,
}

impl ReadDedupCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `tool` is one of the Explorer / Git Review tools eligible for
    /// read deduplication.
    pub fn supports(tool: &str) -> bool {
        DEDUP_TOOLS.contains(&tool)
    }

    /// Check whether `(tool, arguments)` is already satisfied by a live result
    /// in the current turn's context.
    pub fn check(&self, tool: &str, arguments: &Value) -> Option<DedupHit> {
        if !Self::supports(tool) {
            return None;
        }
        if let Some((target, start, end)) = extract_range_request(tool, arguments) {
            let entries = self.ranges.get(&target)?;
            let covered = entries
                .iter()
                .find(|entry| entry.start_line <= start && entry.end_line >= end)?;
            let range_desc = format_range(covered.start_line, covered.end_line);
            let notice = format!(
                "Not re-read: `{tool}` for `{}` ({range_desc}) was already returned earlier in this turn and is in your context above. Reuse that output or request a different line range or file.",
                target.path
            );
            return Some(DedupHit {
                tool: tool.to_owned(),
                notice,
            });
        }

        let key = extract_exact_key(tool, arguments)?;
        if self.exact.contains_key(&key) {
            let label = key
                .path
                .as_deref()
                .filter(|p| !p.is_empty())
                .map(|p| format!(" on `{p}`"))
                .unwrap_or_default();
            let notice = format!(
                "Not re-run: `{tool}`{label} with the same arguments was already returned earlier in this turn and is in your context above. Reuse that result or change your query/path."
            );
            return Some(DedupHit {
                tool: tool.to_owned(),
                notice,
            });
        }
        None
    }

    /// Record a successful read call's `(call_id, tool, arguments)` so later
    /// duplicate or subsumed calls in the same turn hit the cache.
    ///
    /// For `read_file` / `read_version` / `blame_lines`, callers should pass
    /// `covered_end_line` if the output was truncated before the requested
    /// `end_line`; otherwise `None` records the requested range.
    pub fn record(
        &mut self,
        call_id: &str,
        tool: &str,
        arguments: &Value,
        covered_end_line: Option<u32>,
    ) {
        if !Self::supports(tool) {
            return;
        }
        if let Some((target, start, req_end)) = extract_range_request(tool, arguments) {
            let end_line = covered_end_line.unwrap_or(req_end).max(start);
            let entries = self.ranges.entry(target).or_default();
            if !entries.iter().any(|existing| {
                existing.start_line == start
                    && existing.end_line == end_line
                    && existing.call_id == call_id
            }) {
                entries.push(RecordedRange {
                    call_id: call_id.to_owned(),
                    start_line: start,
                    end_line,
                });
            }
            return;
        }
        if let Some(key) = extract_exact_key(tool, arguments) {
            self.exact.insert(key, call_id.to_owned());
        }
    }

    /// Evict cached entries whose backing tool results were masked, condensed,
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

    /// Invalidate all cached reads targeting `path` (and directory/search caches
    /// that may have depended on its contents) after a file mutation.
    pub fn invalidate_path(&mut self, path: &str) {
        let normalized = normalize_path(path);
        self.ranges.retain(|target, _| target.path != normalized);
        self.exact.retain(|key, _| match key.tool.as_str() {
            // Searches and listings can change whenever any file mutates.
            "search_files" | "search_folder" | "find_files" | "list_directory" => false,
            _ => key.path.as_deref() != Some(normalized.as_str()),
        });
    }

    /// Clear all cached entries.
    pub fn invalidate_all(&mut self) {
        self.ranges.clear();
        self.exact.clear();
    }
}

/// Default line span covered by `blame_lines` when `end_line` is omitted or 0
/// (matches `git_review::tools::blame::BLAME_LINES_DEFAULT`).
const BLAME_LINES_DEFAULT_SPAN: u32 = 200;

fn parse_u32_arg(value: &Value) -> Option<u32> {
    match value {
        Value::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}

fn extract_range_request(tool: &str, arguments: &Value) -> Option<(RangeTarget, u32, u32)> {
    if !matches!(tool, "read_file" | "read_version" | "blame_lines") {
        return None;
    }
    let obj = arguments.as_object()?;
    let path = normalize_path(obj.get("path").and_then(Value::as_str)?);
    if path.is_empty() {
        return None;
    }
    let start_line = obj
        .get("start_line")
        .and_then(parse_u32_arg)
        .filter(|v| *v >= 1)
        .unwrap_or(1);
    let raw_end = obj.get("end_line").and_then(parse_u32_arg).unwrap_or(0);
    let end_line = if raw_end == 0 {
        if tool == "blame_lines" {
            start_line.saturating_add(BLAME_LINES_DEFAULT_SPAN - 1)
        } else {
            u32::MAX
        }
    } else if raw_end < start_line {
        // Reject inverted explicit ranges so they bypass dedup and reach the
        // tool's own validation error.
        return None;
    } else {
        raw_end
    };
    // Include normalized revision qualifiers (`side`, `commit`) in the scope so
    // reading or blaming base vs head never collides.
    let scope = match tool {
        "read_version" => {
            let side = obj
                .get("side")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let commit = obj
                .get("commit")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            format!("side={side}|commit={commit}")
        }
        "blame_lines" => {
            let side = obj
                .get("side")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "head".to_owned());
            format!("side={side}")
        }
        _ => String::new(),
    };
    Some((
        RangeTarget {
            tool: tool.to_owned(),
            path,
            scope,
        },
        start_line,
        end_line,
    ))
}

fn extract_exact_key(tool: &str, arguments: &Value) -> Option<ExactKey> {
    let obj = arguments.as_object()?;
    let path = obj
        .get("path")
        .and_then(Value::as_str)
        .map(normalize_path)
        .filter(|p| !p.is_empty());
    let canonical = canonicalize_args(obj);
    Some(ExactKey {
        tool: tool.to_owned(),
        path,
        canonical_args: Value::Object(canonical).to_string(),
    })
}

fn canonicalize_args(obj: &Map<String, Value>) -> Map<String, Value> {
    let mut entries: Vec<(&String, &Value)> = obj.iter().collect();
    entries.sort_by_key(|(a, _)| *a);
    let mut sorted = Map::with_capacity(entries.len());
    for (k, v) in entries {
        let normalized = match (k.as_str(), v) {
            ("path", Value::String(s)) => Value::String(normalize_path(s)),
            (_, Value::String(s)) => Value::String(s.trim().to_owned()),
            (_, Value::Object(inner)) => Value::Object(canonicalize_args(inner)),
            _ => v.clone(),
        };
        sorted.insert(k.clone(), normalized);
    }
    sorted
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let without_dot = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    without_dot.trim_end_matches('/').to_owned()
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

    #[test]
    fn deduplicates_exact_and_subsumed_read_file_ranges() {
        let mut cache = ReadDedupCache::new();
        let broad = json!({"path": "./src/main.rs", "start_line": 1, "end_line": 200});
        assert!(cache.check("read_file", &broad).is_none());

        cache.record("c1", "read_file", &broad, None);

        // Subsumed subrange hits cache.
        let sub = json!({"path": "src/main.rs", "start_line": 40, "end_line": 120});
        let hit = cache.check("read_file", &sub);
        assert!(hit.is_some());
        if let Some(hit) = hit {
            assert!(hit.notice.contains("src/main.rs"), "{}", hit.notice);
            assert!(hit.notice.contains("lines 1-200"), "{}", hit.notice);
        }

        // Overlapping range that extends past end_line does NOT hit cache.
        let extended = json!({"path": "src/main.rs", "start_line": 150, "end_line": 260});
        assert!(cache.check("read_file", &extended).is_none());
    }

    #[test]
    fn truncated_read_records_only_covered_end_line() {
        let mut cache = ReadDedupCache::new();
        let req = json!({"path": "src/big.rs"});
        cache.record("c1", "read_file", &req, Some(150));

        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/big.rs", "start_line": 1, "end_line": 150})
            )
            .is_some());
        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/big.rs", "start_line": 151, "end_line": 300})
            )
            .is_none());
    }

    #[test]
    fn read_version_separates_base_and_head_sides() {
        let mut cache = ReadDedupCache::new();
        let base = json!({"path": "a.rs", "side": "base", "start_line": 1, "end_line": 50});
        let head = json!({"path": "a.rs", "side": "head", "start_line": 1, "end_line": 50});
        cache.record("c1", "read_version", &base, None);

        assert!(cache.check("read_version", &base).is_some());
        assert!(cache.check("read_version", &head).is_none());
    }

    #[test]
    fn deduplicates_explorer_searches_listings_and_git_review_diffs() {
        let mut cache = ReadDedupCache::new();
        let search = json!({"query": "fn parse", "path": "./src/"});
        cache.record("c1", "search_files", &search, None);
        assert!(cache
            .check(
                "search_files",
                &json!({"path": "src", "query": " fn parse "})
            )
            .is_some());

        let diff = json!({"path": "crates/core/lib.rs"});
        cache.record("c2", "review_diff", &diff, None);
        assert!(cache.check("review_diff", &diff).is_some());

        let blame = json!({"path": "crates/core/lib.rs", "start_line": 10, "end_line": 40});
        cache.record("c3", "blame_lines", &blame, None);
        assert!(cache
            .check(
                "blame_lines",
                &json!({"path": "crates/core/lib.rs", "start_line": 15, "end_line": 30})
            )
            .is_some());
    }

    #[test]
    fn invalidates_by_result_id_and_by_mutated_path() {
        let mut cache = ReadDedupCache::new();
        let f1 = json!({"path": "a.rs", "start_line": 1, "end_line": 50});
        let f2 = json!({"path": "b.rs", "start_line": 1, "end_line": 50});
        let search = json!({"query": "foo"});
        cache.record("c1", "read_file", &f1, None);
        cache.record("c2", "read_file", &f2, None);
        cache.record("c3", "search_files", &search, None);

        // Result-id invalidation (e.g. after masking/condensation) only evicts c1.
        cache.invalidate_results(&HashSet::from(["c1".to_owned()]));
        assert!(cache.check("read_file", &f1).is_none());
        assert!(cache.check("read_file", &f2).is_some());
        assert!(cache.check("search_files", &search).is_some());

        // Path mutation invalidates b.rs and global search caches.
        cache.invalidate_path("./b.rs");
        assert!(cache.check("read_file", &f2).is_none());
        assert!(cache.check("search_files", &search).is_none());
    }

    #[test]
    fn ignores_non_dedup_tools() {
        let mut cache = ReadDedupCache::new();
        let args = json!({"query": "news"});
        cache.record("c1", "web_search", &args, None);
        assert!(cache.check("web_search", &args).is_none());
    }

    #[test]
    fn blame_lines_isolates_sides_and_uses_default_200_line_span() {
        let mut cache = ReadDedupCache::new();
        // Omitting `side` defaults to `"head"`; omitting `end_line` defaults to start + 199.
        cache.record(
            "c1",
            "blame_lines",
            &json!({"path": "src/lib.rs", "start_line": 1}),
            None,
        );

        // Explicit `side: "head"` within lines 1..=200 hits cache.
        assert!(cache
            .check(
                "blame_lines",
                &json!({"path": "src/lib.rs", "side": "head", "start_line": 50, "end_line": 200})
            )
            .is_some());
        // Beyond the default 200-line span must NOT falsely hit cache.
        assert!(cache
            .check(
                "blame_lines",
                &json!({"path": "src/lib.rs", "start_line": 150, "end_line": 250})
            )
            .is_none());
        // `side: "base"` is isolated from `"head"`.
        assert!(cache
            .check(
                "blame_lines",
                &json!({"path": "src/lib.rs", "side": "base", "start_line": 1, "end_line": 50})
            )
            .is_none());
    }

    #[test]
    fn parses_string_encoded_line_numbers_and_rejects_inverted_ranges() {
        let mut cache = ReadDedupCache::new();
        cache.record(
            "c1",
            "read_file",
            &json!({"path": "src/main.rs", "start_line": "10", "end_line": "80"}),
            None,
        );
        // Numeric strings and integer ranges interoperate.
        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/main.rs", "start_line": 20, "end_line": 60})
            )
            .is_some());
        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/main.rs", "start_line": "20", "end_line": "60"})
            )
            .is_some());
        // Inverted explicit range (`end_line < start_line`) must bypass dedup.
        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/main.rs", "start_line": 50, "end_line": 20})
            )
            .is_none());
        // Recording an inverted range is also ignored.
        cache.record(
            "c2",
            "read_file",
            &json!({"path": "src/other.rs", "start_line": 100, "end_line": 10}),
            None,
        );
        assert!(cache
            .check(
                "read_file",
                &json!({"path": "src/other.rs", "start_line": 100, "end_line": 120})
            )
            .is_none());
    }
}
