//! Deterministic lightweight tool-call JSON argument repair and leaked-call
//! wrapper stripping.
//!
//! Local reasoning models occasionally emit minor JSON syntax slips inside tool
//! call arguments (trailing commas before `}`/`]`, unescaped literal newlines
//! or tabs inside string values, or markdown code fences). Repairing these
//! deterministically avoids wasting an entire inference round on a retry.

use serde_json::Value;

/// Attempt to parse `raw` as JSON, applying safe deterministic repairs if
/// direct parsing fails:
/// 1. Strips surrounding markdown code fences (````json ... ````).
/// 2. Escapes raw unescaped control characters (`\n`, `\r`, `\t`) inside JSON
///    string literals.
/// 3. Strips trailing commas before `}` or `]` outside of string literals.
///
/// Returns `Some(Value)` only when the repaired text parses as valid JSON.
pub fn repair_tool_arguments(raw: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(raw) {
        return Some(value);
    }
    let unfenced = strip_code_fence(raw.trim());
    if let Ok(value) = serde_json::from_str::<Value>(unfenced) {
        return Some(value);
    }
    let escaped = escape_literal_controls_in_strings(unfenced);
    let cleaned = strip_trailing_commas(&escaped);
    serde_json::from_str::<Value>(&cleaned).ok()
}

/// Parse one leading JSON object or array from `text`, returning the parsed
/// [`Value`] and the remaining trailing slice (for example a closing wrapper
/// tag like `</tool_call>` or `<|tool_call_end|>`).
///
/// Falls back to balanced-bracket extraction + [`repair_tool_arguments`] when
/// the leading JSON contains minor syntax slips such as trailing commas or
/// unescaped literal newlines inside string literals.
pub fn repair_leading_json_value(text: &str) -> Option<(Value, &str)> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    if let Some(Ok(value)) = values.next() {
        let rest = text.get(values.byte_offset()..)?;
        return Some((value, rest));
    }
    let end = balanced_json_prefix_end(text)?;
    let candidate = text.get(..end)?;
    let rest = text.get(end..)?;
    let repaired = repair_tool_arguments(candidate)?;
    Some((repaired, rest))
}

/// Returns the byte offset immediately after the matching closing `}` or `]`
/// of a leading JSON object/array in `text`, accounting for double-quoted
/// strings and backslash escapes.
fn balanced_json_prefix_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !matches!(first, '{' | '[') {
        return None;
    }
    let mut depth = 1usize;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in chars {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth = depth.saturating_add(1),
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx + ch.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Strip one leading written-call wrapper token if present, returning the
/// remaining slice.
///
/// Recognizes Qwen/Hermes `<tool_call>` / `</tool_call>`, Mistral
/// `[TOOL_CALLS]`, and special-token wrappers of the form `<|tool_call...|>`
/// (including `<|tool_call|>`, `<|tool_call_start|>`, `<|tool_call_end|>`,
/// `<|tool_calls_section_start|>`, `<|tool_calls_section_end|>`).
pub fn strip_written_call_wrapper(rest: &str) -> Option<&str> {
    if let Some(after) = rest
        .strip_prefix("<tool_call>")
        .or_else(|| rest.strip_prefix("</tool_call>"))
        .or_else(|| rest.strip_prefix("[TOOL_CALLS]"))
    {
        return Some(after);
    }
    if let Some(after_open) = rest.strip_prefix("<|tool_call") {
        // Bounded scan up to the closing `|>` on the same tag (no whitespace
        // or newlines inside a special-token marker).
        if let Some(close_idx) = after_open.find("|>") {
            let inner = after_open.get(..close_idx)?;
            if close_idx <= 48 && !inner.contains(char::is_whitespace) {
                return after_open.get(close_idx + 2..);
            }
        }
    }
    None
}

fn strip_code_fence(text: &str) -> &str {
    let Some(after_ticks) = text.strip_prefix("```") else {
        return text;
    };
    let body = after_ticks
        .split_once('\n')
        .map_or("", |(_, body)| body)
        .trim_end();
    body.strip_suffix("```").unwrap_or(body).trim()
}

/// Escape literal `\n`, `\r`, and `\t` occurring inside JSON double-quoted
/// strings while leaving structural whitespace untouched.
fn escape_literal_controls_in_strings(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in input.chars() {
        if in_string {
            if escaped {
                out.push(ch);
                escaped = false;
                continue;
            }
            match ch {
                '\\' => {
                    out.push(ch);
                    escaped = true;
                }
                '"' => {
                    out.push(ch);
                    in_string = false;
                }
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                other => out.push(other),
            }
        } else {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
        }
    }
    out
}

/// Remove trailing commas immediately preceding `}` or `]` outside of JSON
/// string literals.
fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut idx = 0usize;

    while let Some(&ch) = chars.get(idx) {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            idx += 1;
            continue;
        }

        if ch == ',' {
            let mut lookahead = idx + 1;
            while let Some(&next) = chars.get(lookahead) {
                if next.is_whitespace() {
                    lookahead += 1;
                } else {
                    break;
                }
            }
            if matches!(chars.get(lookahead), Some('}' | ']')) {
                idx += 1;
                continue;
            }
        }

        out.push(ch);
        idx += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repairs_trailing_commas_in_objects_and_arrays() {
        let raw = r#"{"query": "rust", "tags": ["a", "b",],}"#;
        assert_eq!(
            repair_tool_arguments(raw),
            Some(json!({"query": "rust", "tags": ["a", "b"]}))
        );
    }

    #[test]
    fn repairs_unescaped_newlines_and_tabs_inside_strings() {
        let raw = "{\"query\": \"line 1\nline 2\tindented\"}";
        assert_eq!(
            repair_tool_arguments(raw),
            Some(json!({"query": "line 1\nline 2\tindented"}))
        );
    }

    #[test]
    fn preserves_commas_and_brackets_inside_strings() {
        let raw = r#"{"pattern": ",}", "note": "a, ]",}"#;
        assert_eq!(
            repair_tool_arguments(raw),
            Some(json!({"pattern": ",}", "note": "a, ]"}))
        );
    }

    #[test]
    fn strips_code_fences_and_repairs_combined_slips() {
        let raw = "```json\n{\"path\": \"src/lib.rs\", \"note\": \"first\nsecond\",}\n```";
        assert_eq!(
            repair_tool_arguments(raw),
            Some(json!({"path": "src/lib.rs", "note": "first\nsecond"}))
        );
    }

    #[test]
    fn rejects_genuinely_truncated_json() {
        assert_eq!(repair_tool_arguments(r#"{"query": "cut off"#), None);
    }

    #[test]
    fn strips_all_written_call_wrappers() {
        assert_eq!(strip_written_call_wrapper("<tool_call>rest"), Some("rest"));
        assert_eq!(strip_written_call_wrapper("</tool_call>rest"), Some("rest"));
        assert_eq!(
            strip_written_call_wrapper("[TOOL_CALLS][{\"name\":\"x\"}]"),
            Some("[{\"name\":\"x\"}]")
        );
        assert_eq!(
            strip_written_call_wrapper("<|tool_call_start|>{\"name\":\"x\"}"),
            Some("{\"name\":\"x\"}")
        );
        assert_eq!(strip_written_call_wrapper("<|tool_call_end|>"), Some(""));
        assert_eq!(
            strip_written_call_wrapper("<|tool_calls_section_start|>abc"),
            Some("abc")
        );
        assert_eq!(strip_written_call_wrapper("plain text"), None);
    }

    #[test]
    fn repairs_leading_json_value_before_closing_wrapper_tag() {
        let raw = r#"{"name": "web_search", "arguments": {"query": "y",}}<|tool_call_end|>"#;
        let parsed = repair_leading_json_value(raw);
        assert_eq!(
            parsed,
            Some((
                json!({"name": "web_search", "arguments": {"query": "y"}}),
                "<|tool_call_end|>"
            ))
        );

        let array = r#"[{"name": "web_search", "arguments": {"query": "a\nb",}},]</tool_call>"#;
        let parsed_array = repair_leading_json_value(array);
        assert_eq!(
            parsed_array,
            Some((
                json!([{"name": "web_search", "arguments": {"query": "a\nb"}}]),
                "</tool_call>"
            ))
        );
    }
}
