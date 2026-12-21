//! Compact cross-turn tool-work summary builder.
//!
//! Because raw tool transcripts are not stored verbatim in conversation
//! history, a turn that stops early (e.g. hitting `OUT_OF_ROUNDS_NOTE` or
//! `OUT_OF_TIME_NOTE`) would otherwise lose all record of what files, ranges,
//! URLs, queries, and dead-end errors it already tried when the user replies
//! `"continue"`. [`TurnWorkSummary`] captures a bounded, newest-first working
//! state that persists in assistant message metadata and replays into the next
//! turn's context.

use super::loop_guard::ToolOutcome;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Metadata JSON key under which [`TurnWorkSummary`] is stored on assistant
/// messages.
pub const WORK_SUMMARY_METADATA_KEY: &str = "workSummary";

/// Maximum rendered characters for one replayed continuation summary (~300
/// tokens at 4 chars/token — under 8% of the smallest 4,096-token context
/// window, so replaying working state never starves the continuation turn).
const MAX_RENDERED_CHARS: usize = 1_200;

/// Retention windows per category sized to fit comfortably within
/// [`MAX_RENDERED_CHARS`] while keeping the **newest** actions that a
/// `"continue"` turn needs most urgently.
const MAX_INSPECTED_ITEMS: usize = 24;
const MAX_QUERIES: usize = 12;
const MAX_FAILED_ATTEMPTS: usize = 10;

/// One failed tool attempt recorded so a follow-up `"continue"` turn avoids
/// repeating the same dead end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedAttempt {
    pub tool: String,
    pub target: String,
    pub reason: String,
}

/// Compact working-state summary of the tool work performed during a turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkSummary {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inspected: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queries: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FailedAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
}

impl TurnWorkSummary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.inspected.is_empty()
            && self.queries.is_empty()
            && self.failed.is_empty()
            && self.stop_reason.is_none()
    }

    /// Record the reason the turn stopped early (e.g. `"out_of_rounds"`,
    /// `"out_of_time"`, `"window_full"`, `"repeated_calls"`).
    pub fn set_stop_reason(&mut self, reason: impl Into<String>) {
        self.stop_reason = Some(reason.into());
    }

    /// Record one tool call's target, query, or failure outcome, retaining the
    /// **newest** entries when a category reaches its retention window.
    pub fn record_call(
        &mut self,
        tool: &str,
        arguments: &Value,
        outcome: ToolOutcome,
        error_excerpt: Option<&str>,
    ) {
        let target = describe_target(tool, arguments);
        if outcome == ToolOutcome::Failed {
            let reason = error_excerpt
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_one_line(s, 120))
                .unwrap_or_else(|| "failed".to_owned());
            let attempt = FailedAttempt {
                tool: tool.to_owned(),
                target: if target.is_empty() {
                    tool.to_owned()
                } else {
                    target
                },
                reason,
            };
            push_newest_unique(&mut self.failed, attempt, MAX_FAILED_ATTEMPTS);
            return;
        }

        if let Some(query) = arguments
            .get("query")
            .or_else(|| arguments.get("pattern"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            let suffix = if outcome == ToolOutcome::Empty {
                " (0 matches)"
            } else {
                ""
            };
            let entry = format!("{tool}: {}{suffix}", truncate_one_line(query, 80));
            push_newest_unique(&mut self.queries, entry, MAX_QUERIES);
        }

        if !target.is_empty() {
            push_newest_unique(
                &mut self.inspected,
                format!("{tool}({target})"),
                MAX_INSPECTED_ITEMS,
            );
        }
    }

    /// Parse a persisted [`TurnWorkSummary`] from an assistant message's
    /// metadata JSON object.
    pub fn from_metadata(metadata: &Value) -> Option<Self> {
        let raw = metadata.get(WORK_SUMMARY_METADATA_KEY)?;
        let summary: Self = serde_json::from_value(raw.clone()).ok()?;
        (!summary.is_empty()).then_some(summary)
    }

    /// Render a compact, deterministic working-state block for replaying into
    /// a continuation turn (e.g. when the user replies `"continue"`).
    pub fn render_for_continuation(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        lines.push("[Prior turn tool work summary]".to_owned());
        if let Some(reason) = self.stop_reason.as_deref() {
            lines.push(format!("- Stopped early: {reason}"));
        }
        if !self.inspected.is_empty() {
            lines.push(format!("- Inspected: {}", self.inspected.join("; ")));
        }
        if !self.queries.is_empty() {
            lines.push(format!("- Queries run: {}", self.queries.join("; ")));
        }
        if !self.failed.is_empty() {
            let formatted: Vec<String> = self
                .failed
                .iter()
                .map(|f| format!("{}({}) -> {}", f.tool, f.target, f.reason))
                .collect();
            lines.push(format!("- Failed attempts: {}", formatted.join("; ")));
        }
        let joined = lines.join("\n");
        Some(truncate_chars(&joined, MAX_RENDERED_CHARS))
    }
}

/// Insert `item` at the newest (tail) position, deduplicating any earlier
/// occurrence and evicting the oldest (head) entry when exceeding `max_len`.
fn push_newest_unique<T: PartialEq>(list: &mut Vec<T>, item: T, max_len: usize) {
    if let Some(existing) = list.iter().position(|entry| *entry == item) {
        list.remove(existing);
    }
    list.push(item);
    if list.len() > max_len {
        let overflow = list.len() - max_len;
        list.drain(..overflow);
    }
}

fn describe_target(tool: &str, arguments: &Value) -> String {
    let Some(obj) = arguments.as_object() else {
        return String::new();
    };
    if let Some(path) = obj.get("path").and_then(Value::as_str).map(str::trim) {
        if !path.is_empty() {
            let mut parts = vec![truncate_one_line(path, 80)];
            if let Some(side) = obj.get("side").and_then(Value::as_str) {
                parts.push(side.to_owned());
            }
            match (
                obj.get("start_line").and_then(Value::as_u64),
                obj.get("end_line").and_then(Value::as_u64),
            ) {
                (Some(s), Some(e)) => parts.push(format!("L{s}-{e}")),
                (Some(s), None) => parts.push(format!("L{s}+")),
                _ => {}
            }
            return parts.join(":");
        }
    }
    if let Some(url) = obj.get("url").and_then(Value::as_str).map(str::trim) {
        if !url.is_empty() {
            return truncate_one_line(url, 90);
        }
    }
    if let Some(doc) = obj
        .get("document_id")
        .or_else(|| obj.get("document"))
        .and_then(Value::as_str)
        .map(str::trim)
    {
        if !doc.is_empty() {
            return truncate_one_line(doc, 60);
        }
    }
    if obj.is_empty() && !tool.is_empty() {
        return ".".to_owned();
    }
    String::new()
}

fn truncate_one_line(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    truncate_chars(clean.trim(), max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in text.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn records_inspected_ranges_queries_and_failed_attempts_and_round_trips() {
        let mut summary = TurnWorkSummary::new();
        summary.record_call(
            "read_file",
            &json!({"path": "src/parser.rs", "start_line": 1, "end_line": 120}),
            ToolOutcome::Progress,
            None,
        );
        summary.record_call(
            "search_files",
            &json!({"query": "parse_token"}),
            ToolOutcome::Empty,
            None,
        );
        summary.record_call(
            "fetch_url_content",
            &json!({"url": "https://example.test/broken"}),
            ToolOutcome::Failed,
            Some("404 Not Found"),
        );
        summary.set_stop_reason("out_of_rounds");

        let rendered = summary.render_for_continuation();
        assert!(rendered.is_some());
        if let Some(text) = rendered {
            assert!(text.contains("src/parser.rs:L1-120"), "{text}");
            assert!(text.contains("parse_token (0 matches)"), "{text}");
            assert!(text.contains("https://example.test/broken"), "{text}");
            assert!(text.contains("404 Not Found"), "{text}");
            assert!(text.contains("out_of_rounds"), "{text}");
        }

        // Simulate full JSON metadata persistence + continuation replay decode.
        let persisted = serde_json::to_string(&json!({
            "sources": [],
            WORK_SUMMARY_METADATA_KEY: summary,
        }));
        assert!(persisted.is_ok());
        if let Ok(raw) = persisted {
            let decoded: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let parsed = TurnWorkSummary::from_metadata(&decoded);
            assert_eq!(parsed, Some(summary));
            let replayed = parsed.and_then(|s| s.render_for_continuation());
            assert!(replayed.as_deref().is_some_and(
                |text| text.contains("src/parser.rs:L1-120") && text.contains("out_of_rounds")
            ));
        }
    }

    #[test]
    fn keeps_newest_entries_and_evicts_oldest_when_over_retention_window() {
        let mut summary = TurnWorkSummary::new();
        for idx in 0..(MAX_INSPECTED_ITEMS + 5) {
            summary.record_call(
                "read_file",
                &json!({"path": format!("src/file_{idx}.rs")}),
                ToolOutcome::Progress,
                None,
            );
        }
        assert_eq!(summary.inspected.len(), MAX_INSPECTED_ITEMS);
        assert!(
            !summary
                .inspected
                .iter()
                .any(|item| item.contains("file_0.rs")),
            "oldest entry must be evicted"
        );
        assert!(
            summary
                .inspected
                .last()
                .is_some_and(|item| item.contains(&format!("file_{}.rs", MAX_INSPECTED_ITEMS + 4))),
            "newest entry must be retained"
        );
    }

    #[test]
    fn empty_summary_renders_none() {
        let summary = TurnWorkSummary::new();
        assert!(summary.is_empty());
        assert_eq!(summary.render_for_continuation(), None);
        assert_eq!(
            TurnWorkSummary::from_metadata(&json!({WORK_SUMMARY_METADATA_KEY: summary})),
            None
        );
    }

    #[test]
    fn deduplicates_and_refreshes_position() {
        let mut summary = TurnWorkSummary::new();
        let a = json!({"path": "a.rs", "start_line": 1, "end_line": 10});
        let b = json!({"path": "b.rs", "start_line": 1, "end_line": 10});
        summary.record_call("read_file", &a, ToolOutcome::Progress, None);
        summary.record_call("read_file", &b, ToolOutcome::Progress, None);
        summary.record_call("read_file", &a, ToolOutcome::Progress, None);
        assert_eq!(summary.inspected.len(), 2);
        assert!(summary
            .inspected
            .last()
            .is_some_and(|item| item.contains("a.rs")));
    }
}
