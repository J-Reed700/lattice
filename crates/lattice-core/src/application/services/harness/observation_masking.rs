//! KV-cache-safe discrete-watermark observation masking and newest-first
//! emergency result shedding (with Stage 2 reasoning reclamation).
//!
//! Mutating a different set of historical tool results on every round busts
//! prefix KV caches from the earliest modified message onward. Instead,
//! [`ObservationMasker`] advances a monotonic watermark in discrete pinned
//! batches once condensation's per-turn budget is exhausted, masking aged
//! [`CompletionInput::ToolResult`] payloads beyond the newest
//! `keep_recent_rounds` rounds into deterministic 1-line stubs while leaving
//! everything at or before the watermark byte-identical across subsequent
//! rounds.
//!
//! Emergency overflow shedding ([`shed_newest_results`]) operates in two stages
//! so the window-fit guarantee holds even when in-turn `reasoning_content` is
//! preserved across tool rounds:
//! 1. Shed **newest** oversized `ToolResult` payloads first into
//!    [`SHED_RESULT_PLACEHOLDER`], preserving the warm KV-cache prefix and the
//!    earliest, most-cited evidence.
//! 2. If still over budget after shedding tool results, strip
//!    `"reasoning_content"` / `"reasoning"` fields from **older**
//!    `CompletionInput::Native` assistant replay items first (excluding the
//!    newest `Native` message unless stripping it is required to fit).

use crate::application::ports::llm_port::CompletionInput;
use serde_json::Value;
use std::collections::HashSet;

/// Number of most-recent tool rounds kept verbatim when masking: the current
/// round's evidence plus the immediately preceding round for side-by-side
/// cross-source comparison.
pub const DEFAULT_KEEP_RECENT_ROUNDS: usize = 2;

/// Window occupancy share at which fallback discrete observation masking
/// triggers (aligned with research-notes condensation's 60% window share so
/// fallback masking activates only once condensation has been exhausted).
pub const DEFAULT_MASK_TRIGGER_RATIO: f64 = 0.60;

/// Minimum tool-result length (in chars) worth masking into a 1-line stub.
/// A typical mask stub is ~120–160 characters; requiring 400 characters (~2.5x
/// the stub size) guarantees every masked entry yields meaningful net savings.
pub const DEFAULT_MIN_MASKABLE_CHARS: usize = 400;

/// Reasoning JSON keys emitted on OpenAI/llama.cpp assistant replay objects
/// that may be reclaimed in Stage 2 emergency overflow shedding.
const REASONING_REPLAY_KEYS: [&str; 2] = ["reasoning_content", "reasoning"];

/// Placeholder written when emergency shedding removes an oversized tool result
/// that no longer fits inside the active context window.
pub const SHED_RESULT_PLACEHOLDER: &str = "This result was taken out: with it, the prompt no longer fit in the context window. Answer from the results that are still here, and say so if the answer needed this one.";

/// Configuration for [`ObservationMasker`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObservationMaskConfig {
    pub keep_recent_rounds: usize,
    pub mask_trigger_ratio: f64,
    pub min_maskable_chars: usize,
}

impl Default for ObservationMaskConfig {
    fn default() -> Self {
        Self {
            keep_recent_rounds: DEFAULT_KEEP_RECENT_ROUNDS,
            mask_trigger_ratio: DEFAULT_MASK_TRIGGER_RATIO,
            min_maskable_chars: DEFAULT_MIN_MASKABLE_CHARS,
        }
    }
}

/// Summary of one discrete observation-masking pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaskBatchOutcome {
    /// Call IDs of the [`CompletionInput::ToolResult`] items replaced by stubs.
    pub masked_ids: HashSet<String>,
    /// Approximate characters freed by masking.
    pub chars_freed: usize,
    /// Monotonic watermark index after the batch.
    pub new_watermark: usize,
}

/// Summary of one emergency shedding pass ([`shed_newest_results`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShedOutcome {
    /// Call IDs of `ToolResult` items replaced with [`SHED_RESULT_PLACEHOLDER`].
    pub shed_result_ids: HashSet<String>,
    /// Number of `Native` assistant messages whose reasoning trace was
    /// stripped in Stage 2 when tool-result shedding alone was not enough.
    pub stripped_reasoning_messages: usize,
    /// Approximate characters reclaimed across both stages.
    pub chars_freed: usize,
}

impl ShedOutcome {
    /// Whether nothing could be reclaimed from the transcript.
    pub fn is_empty(&self) -> bool {
        self.shed_result_ids.is_empty() && self.stripped_reasoning_messages == 0
    }
}

/// Stateful, monotonic-watermark observation masker for one agent turn.
#[derive(Debug, Clone)]
pub struct ObservationMasker {
    config: ObservationMaskConfig,
    /// Exclusive upper index through which historical `ToolResult` entries have
    /// already been masked. Never moves backwards unless [`Self::reset_watermark`]
    /// is called after a full transcript splice (e.g. research-notes condensation).
    watermark: usize,
}

impl Default for ObservationMasker {
    fn default() -> Self {
        Self::new(ObservationMaskConfig::default())
    }
}

impl ObservationMasker {
    pub fn new(config: ObservationMaskConfig) -> Self {
        Self {
            config,
            watermark: 0,
        }
    }

    /// Current exclusive watermark index into the transcript.
    pub fn watermark(&self) -> usize {
        self.watermark
    }

    /// Re-align the watermark after an external transcript splice (for example
    /// after condensing `loop_start..` into research notes).
    pub fn reset_watermark(&mut self, index: usize) {
        self.watermark = index;
    }

    /// Whether the current in-flight character count crosses the discrete batch
    /// masking threshold for `window_chars`.
    pub fn should_mask(&self, window_chars: usize, in_flight_chars: usize) -> bool {
        window_chars > 0
            && (in_flight_chars as f64) > (window_chars as f64) * self.config.mask_trigger_ratio
    }

    /// Mask aged tool results in one discrete pinned batch when `in_flight_chars`
    /// crosses the trigger threshold, keeping the newest `keep_recent_rounds`
    /// rounds untouched.
    ///
    /// Indices `< self.watermark` are never revisited, preserving prefix bytes
    /// across turns.
    pub fn mask_oldest_batch(
        &mut self,
        input: &mut [CompletionInput],
        loop_start: usize,
        window_chars: usize,
        in_flight_chars: usize,
    ) -> MaskBatchOutcome {
        if !self.should_mask(window_chars, in_flight_chars) {
            return MaskBatchOutcome {
                masked_ids: HashSet::new(),
                chars_freed: 0,
                new_watermark: self.watermark,
            };
        }
        self.mask_oldest_batch_unconditional(input, loop_start)
    }

    /// Mask every eligible `ToolResult` in `watermark.max(loop_start)..cutoff`,
    /// where `cutoff` is the start of the newest `keep_recent_rounds` rounds.
    pub fn mask_oldest_batch_unconditional(
        &mut self,
        input: &mut [CompletionInput],
        loop_start: usize,
    ) -> MaskBatchOutcome {
        let start = self.watermark.max(loop_start).min(input.len());
        let cutoff = recent_rounds_cutoff(input, loop_start, self.config.keep_recent_rounds);
        if cutoff <= start {
            return MaskBatchOutcome {
                masked_ids: HashSet::new(),
                chars_freed: 0,
                new_watermark: self.watermark,
            };
        }

        // Precompute stubs from an immutable view before mutating outputs so we
        // can look up each result's matching `ToolCall` cleanly.
        let mut planned_stubs: Vec<(usize, String, String, usize)> = Vec::new();
        for idx in start..cutoff {
            let Some(CompletionInput::ToolResult { id, output }) = input.get(idx) else {
                continue;
            };
            let before_chars = output.chars().count();
            if before_chars < self.config.min_maskable_chars {
                continue;
            }
            let stub = build_mask_stub(input, id, before_chars);
            let stub_chars = stub.chars().count();
            if before_chars > stub_chars {
                planned_stubs.push((idx, id.clone(), stub, before_chars - stub_chars));
            }
        }

        let mut masked_ids = HashSet::new();
        let mut chars_freed = 0usize;
        for (idx, id, stub, freed) in planned_stubs {
            if let Some(CompletionInput::ToolResult { output, .. }) = input.get_mut(idx) {
                *output = stub;
                masked_ids.insert(id);
                chars_freed = chars_freed.saturating_add(freed);
            }
        }

        // Advance the monotonic watermark to `cutoff` even if every entry in the
        // batch was already short, so those indices are never re-scanned.
        self.watermark = cutoff;
        MaskBatchOutcome {
            masked_ids,
            chars_freed,
            new_watermark: self.watermark,
        }
    }
}

/// Emergency newest-first overflow shedding after `loop_start`:
///
/// - **Stage 1**: replaces the **newest** oversized `ToolResult` payloads
///   first with [`SHED_RESULT_PLACEHOLDER`] until at least `excess` characters
///   are freed, preserving the warm KV-cache prefix and the earliest, most-
///   cited evidence.
/// - **Stage 2**: if Stage 1 could not reclaim `excess` characters (for example
///   when preserved in-turn `reasoning_content` occupies the window), strips
///   `"reasoning_content"` / `"reasoning"` fields from **older**
///   `CompletionInput::Native` assistant replay messages first (excluding the
///   newest `Native` item), falling back to the newest `Native` item only if
///   the prompt still exceeds `excess`.
pub fn shed_newest_results(
    input: &mut [CompletionInput],
    loop_start: usize,
    excess: usize,
) -> ShedOutcome {
    let note_chars = SHED_RESULT_PLACEHOLDER.chars().count();
    let mut outcome = ShedOutcome::default();

    // Stage 1: shed newest ToolResult payloads first to preserve the warm
    // prefix cache and the earliest-cited evidence.
    for item in input.iter_mut().skip(loop_start).rev() {
        if !outcome.shed_result_ids.is_empty() && outcome.chars_freed >= excess {
            break;
        }
        if let CompletionInput::ToolResult { id, output } = item {
            let chars = output.chars().count();
            if chars > note_chars {
                outcome.chars_freed = outcome.chars_freed.saturating_add(chars - note_chars);
                *output = SHED_RESULT_PLACEHOLDER.to_owned();
                outcome.shed_result_ids.insert(id.clone());
            }
        }
    }

    // Stage 2: if still short of `excess` (or nothing was shed yet), reclaim
    // preserved in-turn reasoning fields from older Native replay items first,
    // keeping the newest Native item intact unless stripping it is needed.
    if outcome.is_empty() || outcome.chars_freed < excess {
        let native_indices: Vec<usize> = input
            .iter()
            .enumerate()
            .skip(loop_start)
            .filter_map(|(idx, item)| matches!(item, CompletionInput::Native { .. }).then_some(idx))
            .collect();
        let (last_native, older_natives) = match native_indices.split_last() {
            Some((&last, older)) => (Some(last), older),
            None => (None, &[][..]),
        };

        for &idx in older_natives {
            if !outcome.is_empty() && outcome.chars_freed >= excess {
                break;
            }
            if let Some(CompletionInput::Native { value }) = input.get_mut(idx) {
                let freed = strip_native_reasoning_fields(value);
                if freed > 0 {
                    outcome.chars_freed = outcome.chars_freed.saturating_add(freed);
                    outcome.stripped_reasoning_messages =
                        outcome.stripped_reasoning_messages.saturating_add(1);
                }
            }
        }

        if (outcome.is_empty() || outcome.chars_freed < excess) && last_native.is_some() {
            if let Some(CompletionInput::Native { value }) =
                last_native.and_then(|idx| input.get_mut(idx))
            {
                let freed = strip_native_reasoning_fields(value);
                if freed > 0 {
                    outcome.chars_freed = outcome.chars_freed.saturating_add(freed);
                    outcome.stripped_reasoning_messages =
                        outcome.stripped_reasoning_messages.saturating_add(1);
                }
            }
        }
    }

    outcome
}

/// Remove `"reasoning_content"` / `"reasoning"` keys from a `Native` JSON
/// object message, returning the approximate characters reclaimed.
fn strip_native_reasoning_fields(value: &mut Value) -> usize {
    let Some(map) = value.as_object_mut() else {
        return 0;
    };
    let mut freed = 0usize;
    for key in REASONING_REPLAY_KEYS {
        if let Some(removed) = map.remove(key) {
            let chars = match removed {
                Value::String(s) => s.chars().count(),
                Value::Null => 0,
                other => other.to_string().chars().count(),
            };
            freed = freed.saturating_add(chars);
        }
    }
    freed
}

/// Find the index in `input` where the newest `keep_recent_rounds` tool rounds
/// begin. A round starts at the first non-`ToolResult` item following a
/// `ToolResult` (or at the first item at/after `loop_start`).
fn recent_rounds_cutoff(
    input: &[CompletionInput],
    loop_start: usize,
    keep_recent_rounds: usize,
) -> usize {
    if loop_start >= input.len() {
        return input.len();
    }
    let mut round_starts: Vec<usize> = Vec::new();
    let mut in_results = false;
    for (idx, item) in input.iter().enumerate().skip(loop_start) {
        match item {
            CompletionInput::ToolResult { .. } => {
                if round_starts.is_empty() {
                    round_starts.push(idx);
                }
                in_results = true;
            }
            _ => {
                if round_starts.is_empty() || in_results {
                    round_starts.push(idx);
                    in_results = false;
                }
            }
        }
    }

    if keep_recent_rounds == 0 {
        return input.len();
    }
    if round_starts.len() <= keep_recent_rounds {
        return loop_start;
    }
    round_starts
        .get(round_starts.len() - keep_recent_rounds)
        .copied()
        .unwrap_or(loop_start)
}

/// Builds a deterministic, single-line stub summarizing a masked `ToolResult`.
fn build_mask_stub(input: &[CompletionInput], result_id: &str, original_chars: usize) -> String {
    if let Some((name, detail)) = find_call_summary(input, result_id) {
        if detail.is_empty() {
            format!(
                "[Masked earlier result of {name} ({original_chars} chars) — already inspected; re-read if needed]"
            )
        } else {
            format!(
                "[Masked earlier result of {name} ({detail}, {original_chars} chars) — already inspected; re-read if needed]"
            )
        }
    } else {
        format!(
            "[Masked earlier tool result ({original_chars} chars) — already inspected; re-read if needed]"
        )
    }
}

/// Locates the tool name and compact key argument for `result_id` from either
/// `CompletionInput::ToolCall` or an OpenAI-shaped `CompletionInput::Native`
/// assistant message.
fn find_call_summary(input: &[CompletionInput], result_id: &str) -> Option<(String, String)> {
    for item in input {
        match item {
            CompletionInput::ToolCall {
                id,
                name,
                arguments,
            } if id == result_id => {
                return Some((name.clone(), compact_arg_hint(arguments)));
            }
            CompletionInput::Native { value } => {
                if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let matches_id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .is_some_and(|id| id == result_id);
                        if !matches_id {
                            continue;
                        }
                        let name = call
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let args_val = call
                            .pointer("/function/arguments")
                            .and_then(Value::as_str)
                            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                            .unwrap_or(Value::Null);
                        return Some((name.to_owned(), compact_arg_hint(&args_val)));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Compact argument summary for a 1-line mask stub (at most 2 key hints so the
/// stub stays well below [`DEFAULT_MIN_MASKABLE_CHARS`]).
fn compact_arg_hint(arguments: &Value) -> String {
    const KEYS: [&str; 7] = [
        "path",
        "url",
        "query",
        "pattern",
        "document_id",
        "handle",
        "offset",
    ];
    let Some(obj) = arguments.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for key in KEYS {
        if let Some(val) = obj.get(key) {
            let rendered = match val.as_str() {
                Some(s) => truncate_chars(s.trim(), 60),
                None => truncate_chars(&val.to_string(), 30),
            };
            if !rendered.is_empty() {
                parts.push(format!("{key}={rendered}"));
            }
        }
        if parts.len() >= 2 {
            break;
        }
    }
    if let (Some(start), Some(end)) = (obj.get("start_line"), obj.get("end_line")) {
        parts.push(format!("lines={start}-{end}"));
    } else if let Some(start) = obj.get("start_line") {
        parts.push(format!("start_line={start}"));
    }
    parts.join(", ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in text.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\r' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(text: &str) -> CompletionInput {
        CompletionInput::Message {
            role: "user".into(),
            content: text.into(),
        }
    }

    fn call(id: &str, name: &str, args: Value) -> CompletionInput {
        CompletionInput::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: args,
        }
    }

    fn result(id: &str, body: String) -> CompletionInput {
        CompletionInput::ToolResult {
            id: id.into(),
            output: body,
        }
    }

    #[test]
    fn masks_oldest_rounds_and_keeps_recent_k_rounds_verbatim() {
        let mut input = vec![
            user("question"),
            call(
                "c1",
                "read_file",
                json!({"path": "src/a.rs", "start_line": 1, "end_line": 50}),
            ),
            result("c1", "a".repeat(1_200)),
            call("c2", "read_file", json!({"path": "src/b.rs"})),
            result("c2", "b".repeat(1_200)),
            call("c3", "read_file", json!({"path": "src/c.rs"})),
            result("c3", "c".repeat(1_200)),
        ];

        let mut masker = ObservationMasker::default();
        let outcome = masker.mask_oldest_batch(&mut input, 1, 4_000, 3_600);
        assert_eq!(outcome.masked_ids, HashSet::from(["c1".to_owned()]));
        assert!(outcome.chars_freed > 1_000);
        assert_eq!(outcome.new_watermark, 3);

        assert!(matches!(
            input.get(2),
            Some(CompletionInput::ToolResult { output, .. })
                if output.contains("read_file")
                    && output.contains("path=src/a.rs")
                    && output.contains("lines=1-50")
        ));
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(4) {
            assert_eq!(output.len(), 1_200);
        }
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(6) {
            assert_eq!(output.len(), 1_200);
        }
    }

    #[test]
    fn watermark_preserves_prefix_bytes_across_subsequent_turns() {
        let mut input = vec![
            user("question"),
            call("c1", "search_files", json!({"query": "alpha"})),
            result("c1", "x".repeat(1_000)),
            call("c2", "search_files", json!({"query": "beta"})),
            result("c2", "y".repeat(1_000)),
            call("c3", "search_files", json!({"query": "gamma"})),
            result("c3", "z".repeat(1_000)),
        ];
        let mut masker = ObservationMasker::default();
        let first = masker.mask_oldest_batch(&mut input, 1, 3_000, 3_000);
        assert_eq!(first.masked_ids, HashSet::from(["c1".to_owned()]));
        let prefix_after_first = serde_json::to_string(input.get(..3).unwrap_or_default()).ok();

        input.push(call("c4", "search_files", json!({"query": "delta"})));
        input.push(result("c4", "w".repeat(1_000)));
        let second = masker.mask_oldest_batch(&mut input, 1, 3_000, 3_000);
        assert_eq!(second.masked_ids, HashSet::from(["c2".to_owned()]));

        let prefix_after_second = serde_json::to_string(input.get(..3).unwrap_or_default()).ok();
        assert_eq!(prefix_after_first, prefix_after_second);
    }

    #[test]
    fn below_trigger_threshold_does_not_mask() {
        let mut input = vec![
            user("q"),
            call("c1", "read_file", json!({"path": "a.rs"})),
            result("c1", "a".repeat(1_000)),
            call("c2", "read_file", json!({"path": "b.rs"})),
            result("c2", "b".repeat(1_000)),
            call("c3", "read_file", json!({"path": "c.rs"})),
            result("c3", "c".repeat(1_000)),
        ];
        let mut masker = ObservationMasker::default();
        let outcome = masker.mask_oldest_batch(&mut input, 1, 10_000, 3_000);
        assert!(outcome.masked_ids.is_empty());
        assert_eq!(outcome.chars_freed, 0);
        assert_eq!(masker.watermark(), 0);
    }

    #[test]
    fn short_results_are_not_masked() {
        let mut input = vec![
            user("q"),
            call("c1", "list_directory", json!({})),
            result("c1", "src/\nCargo.toml".into()),
            call("c2", "read_file", json!({"path": "b.rs"})),
            result("c2", "b".repeat(800)),
            call("c3", "read_file", json!({"path": "c.rs"})),
            result("c3", "c".repeat(800)),
        ];
        let mut masker = ObservationMasker::default();
        let outcome = masker.mask_oldest_batch(&mut input, 1, 2_000, 1_800);
        assert!(outcome.masked_ids.is_empty());
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(2) {
            assert_eq!(output, "src/\nCargo.toml");
        }
    }

    #[test]
    fn shed_newest_results_drops_newest_first_and_preserves_prefix() {
        let mut input = vec![
            user("question"),
            result("oldest", "a".repeat(2_000)),
            result("middle", "b".repeat(2_000)),
            result("newest", "c".repeat(2_000)),
        ];
        let first_shed = shed_newest_results(&mut input, 1, 100);
        assert_eq!(
            first_shed.shed_result_ids,
            HashSet::from(["newest".to_owned()])
        );
        assert_eq!(first_shed.stripped_reasoning_messages, 0);
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(1) {
            assert_eq!(output.len(), 2_000, "oldest prefix result must survive");
        }

        let second_shed = shed_newest_results(&mut input, 1, 100_000);
        assert_eq!(
            second_shed.shed_result_ids,
            HashSet::from(["middle".to_owned(), "oldest".to_owned()])
        );
        assert!(shed_newest_results(&mut input, 1, 100).is_empty());
    }

    #[test]
    fn stage_two_reclaims_older_native_reasoning_first_before_newest() {
        let mut input = vec![
            user("question"),
            CompletionInput::Native {
                value: json!({
                    "role": "assistant",
                    "content": "",
                    "reasoning_content": "r".repeat(3_000),
                    "tool_calls": [{"id": "c1"}]
                }),
            },
            result("c1", "short".into()),
            CompletionInput::Native {
                value: json!({
                    "role": "assistant",
                    "content": "",
                    "reasoning": "n".repeat(3_000),
                    "tool_calls": [{"id": "c2"}]
                }),
            },
            result("c2", "short".into()),
        ];

        // Stage 1 cannot shed the short results; Stage 2 strips the older
        // Native message's `reasoning_content` while keeping the newest intact.
        let first = shed_newest_results(&mut input, 1, 2_000);
        assert!(first.shed_result_ids.is_empty());
        assert_eq!(first.stripped_reasoning_messages, 1);
        assert_eq!(first.chars_freed, 3_000);
        assert!(matches!(
            input.get(1),
            Some(CompletionInput::Native { value }) if value.get("reasoning_content").is_none()
        ));
        assert!(matches!(
            input.get(3),
            Some(CompletionInput::Native { value }) if value.get("reasoning").is_some()
        ));

        // A second pass reclaims the remaining newest reasoning field as last resort.
        let second = shed_newest_results(&mut input, 1, 2_000);
        assert_eq!(second.stripped_reasoning_messages, 1);
        assert!(matches!(
            input.get(3),
            Some(CompletionInput::Native { value }) if value.get("reasoning").is_none()
        ));
        // Nothing left to shed -> empty outcome guarantees termination.
        assert!(shed_newest_results(&mut input, 1, 2_000).is_empty());
    }

    #[test]
    fn native_assistant_tool_calls_populate_mask_stub_metadata() {
        let mut input = vec![
            user("q"),
            CompletionInput::Native {
                value: json!({
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_native_1",
                        "type": "function",
                        "function": {
                            "name": "review_diff",
                            "arguments": "{\"path\":\"crates/core/lib.rs\"}"
                        }
                    }]
                }),
            },
            result("call_native_1", "d".repeat(900)),
            call("c2", "read_file", json!({"path": "x.rs"})),
            result("c2", "x".repeat(900)),
            call("c3", "read_file", json!({"path": "y.rs"})),
            result("c3", "y".repeat(900)),
        ];
        let mut masker = ObservationMasker::default();
        let outcome = masker.mask_oldest_batch(&mut input, 1, 2_000, 2_000);
        assert_eq!(
            outcome.masked_ids,
            HashSet::from(["call_native_1".to_owned()])
        );
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(2) {
            assert!(output.contains("review_diff"), "{output}");
            assert!(output.contains("path=crates/core/lib.rs"), "{output}");
        }
    }
}
