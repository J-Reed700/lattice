//! KV-cache-safe discrete-watermark observation masking and oldest-first
//! emergency result shedding.
//!
//! Mutating a different set of historical tool results on every round busts
//! prefix KV caches from the earliest modified message onward. Instead,
//! [`ObservationMasker`] advances a monotonic watermark in discrete pinned
//! batches, masking aged [`CompletionInput::ToolResult`] payloads beyond the
//! newest `keep_recent_rounds` rounds into deterministic 1-line stubs while
//! leaving everything at or before the watermark byte-identical across
//! subsequent rounds.

use crate::application::ports::llm_port::CompletionInput;
use serde_json::Value;
use std::collections::HashSet;

/// Default number of most-recent tool rounds kept verbatim when masking.
pub const DEFAULT_KEEP_RECENT_ROUNDS: usize = 2;

/// Default window occupancy share at which a discrete observation-masking batch
/// triggers (ahead of LLM condensation so most long turns stay cache-warm
/// without paying a condensation inference call).
pub const DEFAULT_MASK_TRIGGER_RATIO: f64 = 0.55;

/// Minimum tool-result length (in chars) worth masking into a 1-line stub.
pub const DEFAULT_MIN_MASKABLE_CHARS: usize = 400;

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

/// Takes the **oldest** tool results after `loop_start` out of `input` until at
/// least `excess` characters are freed, leaving [`SHED_RESULT_PLACEHOLDER`] in
/// each shed result's place so every tool call keeps an answer while the newest
/// (most relevant) results survive.
///
/// Returns the call IDs of shed results.
pub fn shed_oldest_results(
    input: &mut [CompletionInput],
    loop_start: usize,
    excess: usize,
) -> HashSet<String> {
    let note_chars = SHED_RESULT_PLACEHOLDER.chars().count();
    let mut freed = 0usize;
    let mut shed = HashSet::new();
    for item in input.iter_mut().skip(loop_start) {
        if !shed.is_empty() && freed >= excess {
            break;
        }
        if let CompletionInput::ToolResult { id, output } = item {
            let chars = output.chars().count();
            if chars > note_chars {
                freed = freed.saturating_add(chars - note_chars);
                *output = SHED_RESULT_PLACEHOLDER.to_owned();
                shed.insert(id.clone());
            }
        }
    }
    shed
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
            // Round 1 (indices 1..3)
            call(
                "c1",
                "read_file",
                json!({"path": "src/a.rs", "start_line": 1, "end_line": 50}),
            ),
            result("c1", "a".repeat(1_200)),
            // Round 2 (indices 3..5)
            call("c2", "read_file", json!({"path": "src/b.rs"})),
            result("c2", "b".repeat(1_200)),
            // Round 3 (indices 5..7)
            call("c3", "read_file", json!({"path": "src/c.rs"})),
            result("c3", "c".repeat(1_200)),
        ];

        let mut masker = ObservationMasker::default();
        let outcome = masker.mask_oldest_batch(&mut input, 1, 4_000, 3_600);
        assert_eq!(outcome.masked_ids, HashSet::from(["c1".to_owned()]));
        assert!(outcome.chars_freed > 1_000);
        assert_eq!(outcome.new_watermark, 3);

        // Round 1 result replaced with compact stub containing tool and path.
        assert!(matches!(
            input.get(2),
            Some(CompletionInput::ToolResult { output, .. })
                if output.contains("read_file")
                    && output.contains("path=src/a.rs")
                    && output.contains("lines=1-50")
        ));
        // Rounds 2 & 3 remain untouched.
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

        // Append round 4 and trigger another discrete batch.
        input.push(call("c4", "search_files", json!({"query": "delta"})));
        input.push(result("c4", "w".repeat(1_000)));
        let second = masker.mask_oldest_batch(&mut input, 1, 3_000, 3_000);
        assert_eq!(second.masked_ids, HashSet::from(["c2".to_owned()]));

        // Everything before the previous watermark remained byte-identical!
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
    fn shed_oldest_results_drops_oldest_first_and_preserves_newest() {
        let mut input = vec![
            user("question"),
            result("oldest", "a".repeat(2_000)),
            result("middle", "b".repeat(2_000)),
            result("newest", "c".repeat(2_000)),
        ];
        let first_shed = shed_oldest_results(&mut input, 1, 100);
        assert_eq!(first_shed, HashSet::from(["oldest".to_owned()]));
        if let Some(CompletionInput::ToolResult { output, .. }) = input.get(3) {
            assert_eq!(output.len(), 2_000, "newest result must survive");
        }

        let second_shed = shed_oldest_results(&mut input, 1, 100_000);
        assert_eq!(
            second_shed,
            HashSet::from(["middle".to_owned(), "newest".to_owned()])
        );
        assert!(shed_oldest_results(&mut input, 1, 100).is_empty());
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
