//! Read deduplication adapter and cross-turn work summary helper for
//! [`super::ToolCalls`].

use lattice_core::application::services::harness::loop_guard::ToolOutcome;
use lattice_core::application::services::harness::read_dedup::{
    canonical_json_args, normalize_relative_path, parse_u32_arg, DedupHit, ReadDedupCache,
    ReadDedupKey,
};
use lattice_core::application::services::harness::turn_work_summary::TurnWorkSummary;
use lattice_core::application::services::tool_handles::SourceResult;
use serde_json::Value;
use std::collections::HashSet;

/// Default line span covered by `blame_lines` when `end_line` is omitted or 0
/// (matches `git_review::tools::blame::BLAME_LINES_DEFAULT`).
const BLAME_LINES_DEFAULT_SPAN: u32 = 200;

/// Per-turn Explorer/Git Review read-deduplication cache paired with the
/// cross-turn working-state summary persisted for `"continue"`.
#[derive(Debug, Default)]
pub(super) struct CallMemo {
    read_dedup: ReadDedupCache,
    work_summary: TurnWorkSummary,
}

impl CallMemo {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn check_read(&self, tool: &str, arguments: &Value) -> Option<DedupHit> {
        read_dedup_key(tool, arguments).and_then(|key| self.read_dedup.check(&key))
    }

    pub(super) fn record_success(
        &mut self,
        id: &str,
        tool: &str,
        arguments: &Value,
        source_read: Option<&SourceResult>,
    ) {
        if let Some(key) = read_dedup_key(tool, arguments) {
            let covered_end_line = source_read.and_then(|src| {
                src.read_on
                    .as_ref()
                    .and_then(|resume| resume.arguments.get("start_line"))
                    .and_then(Value::as_u64)
                    .and_then(|next| u32::try_from(next).ok())
                    .map(|next| next.saturating_sub(1))
            });
            self.read_dedup.record(id, key, covered_end_line);
        }
        self.work_summary
            .record_call(tool, arguments, ToolOutcome::Progress, None);
    }

    pub(super) fn record_failure(
        &mut self,
        tool: &str,
        arguments: &Value,
        error_excerpt: Option<&str>,
    ) {
        self.work_summary
            .record_call(tool, arguments, ToolOutcome::Failed, error_excerpt);
    }

    pub(super) fn invalidate_results(&mut self, result_ids: &HashSet<String>) {
        self.read_dedup.invalidate_results(result_ids);
    }

    pub(super) fn set_stop_reason(&mut self, reason: &str) {
        self.work_summary.set_stop_reason(reason);
    }

    pub(super) fn take_work_summary(&mut self) -> Option<TurnWorkSummary> {
        let summary = std::mem::take(&mut self.work_summary);
        (!summary.is_empty()).then_some(summary)
    }
}

/// Build a domain-pure [`ReadDedupKey`] for Explorer and Git Review read tools.
/// Non-dedup tools and malformed/inverted ranges return `None` so they bypass
/// deduplication and reach the tool's own validation/execution path.
fn read_dedup_key(tool: &str, arguments: &Value) -> Option<ReadDedupKey> {
    let obj = arguments.as_object()?;
    match tool {
        "read_file" | "read_version" | "blame_lines" => {
            let path = normalize_relative_path(obj.get("path")?.as_str()?);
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
                return None;
            } else {
                raw_end
            };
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
            Some(ReadDedupKey::Range {
                tool: tool.to_owned(),
                resource: path,
                scope,
                start_line,
                end_line,
            })
        }
        "search_files" | "list_directory" | "find_files" | "search_folder" | "review_diff" => {
            let label = obj
                .get("path")
                .and_then(Value::as_str)
                .map(normalize_relative_path)
                .filter(|p| !p.is_empty());
            Some(ReadDedupKey::Exact {
                tool: tool.to_owned(),
                label,
                canonical_args: canonical_json_args(obj),
            })
        }
        _ => None,
    }
}
