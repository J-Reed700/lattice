//! Gemini's OpenAI-compatible chat completion stream chunks.

use std::collections::BTreeMap;

use lattice_core::shared::error::Result;
use serde_json::{json, Value};

use super::super::EventDecoder;
use crate::features::llm::cloud::streaming::{Callback, ReasoningParts};
use crate::features::llm::cloud::{field, set_field};

#[derive(Default)]
pub(super) struct Events {
    tool_calls: BTreeMap<u64, ToolCallDraft>,
    last_tool_index: Option<u64>,
    text: String,
    reasoning_text: String,
    finish_reason: Option<String>,
    usage: Option<Value>,
    /// A llama.cpp-style `timings` object, which an OpenAI-compatible
    /// llama-server sends with its last chunk.
    timings: Option<Value>,
    reasoning: ReasoningParts,
    begun: bool,
    token_events: usize,
}

#[derive(Default)]
struct ToolCallDraft {
    id: String,
    name: String,
    arguments: String,
    /// Gemini 3's `extra_content` (its `google.thought_signature`), which the
    /// next round must send back with the call or be refused.
    extra_content: serde_json::Map<String, Value>,
}

impl EventDecoder for Events {
    fn event(
        &mut self,
        event: &Value,
        _kind: &str,
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<()> {
        if let Some(usage) = field(event, "usage").as_object() {
            self.usage = Some(Value::Object(usage.clone()));
        }
        if let Some(timings) = event.get("timings").filter(|timings| timings.is_object()) {
            self.timings = Some(timings.clone());
        }
        let choices = match field(event, "choices").as_array() {
            Some(choices) => choices,
            None => return Ok(()),
        };
        let mut emitted_token = false;
        for choice in choices {
            if let Some(reason) = field(choice, "finish_reason")
                .as_str()
                .filter(|reason| !reason.is_empty())
            {
                self.finish_reason = Some(reason.to_string());
            }
            let delta = field(choice, "delta");
            if !delta.is_object() {
                continue;
            }
            if let Some(text) = field(delta, "content").as_str().filter(|t| !t.is_empty()) {
                self.begun = true;
                emitted_token = true;
                self.text.push_str(text);
                on_text(text.to_owned())?;
            }
            if let Some(reasoning) = field(delta, "reasoning_content")
                .as_str()
                .or_else(|| field(delta, "reasoning").as_str())
                .or_else(|| field(delta, "thought").as_str())
                .filter(|t| !t.is_empty())
            {
                self.begun = true;
                emitted_token = true;
                self.reasoning_text.push_str(reasoning);
                self.reasoning
                    .push((String::new(), 0), reasoning, on_reasoning)?;
            }
            if let Some(tool_calls) = field(delta, "tool_calls").as_array() {
                self.begun |= !tool_calls.is_empty();
                for (pos, call) in tool_calls.iter().enumerate() {
                    let incoming_id = field(call, "id").as_str().filter(|id| !id.is_empty());
                    let function = field(call, "function");
                    let incoming_name = field(function, "name")
                        .as_str()
                        .filter(|name| !name.is_empty());
                    let index = if let Some(explicit) = field(call, "index").as_u64() {
                        explicit
                    } else if let Some((&existing_idx, _)) = incoming_id
                        .and_then(|id| self.tool_calls.iter().find(|(_, draft)| draft.id == id))
                    {
                        existing_idx
                    } else if let Some(active_idx) = self.last_tool_index {
                        let start_new = match self.tool_calls.get(&active_idx) {
                            Some(active) => {
                                let new_id = incoming_id.is_some()
                                    && (!active.id.is_empty()
                                        || !active.name.is_empty()
                                        || !active.arguments.is_empty());
                                let new_unindexed_in_chunk = pos > 0;
                                let new_separate_call = incoming_id.is_none()
                                    && incoming_name.is_some()
                                    && !active.name.is_empty()
                                    && !active.arguments.is_empty();
                                new_id || new_unindexed_in_chunk || new_separate_call
                            }
                            None => true,
                        };
                        if start_new {
                            self.tool_calls
                                .keys()
                                .next_back()
                                .map_or(0, |k| k.saturating_add(1))
                        } else {
                            active_idx
                        }
                    } else {
                        self.tool_calls
                            .keys()
                            .next_back()
                            .map_or(0, |k| k.saturating_add(1))
                    };
                    self.last_tool_index = Some(index);
                    let draft = self.tool_calls.entry(index).or_default();
                    if let Some(id) = incoming_id {
                        draft.id = id.to_owned();
                    }
                    if let Some(name) = field(function, "name").as_str() {
                        if !name.is_empty() {
                            emitted_token = true;
                        }
                        draft.name.push_str(name);
                    }
                    if let Some(args) = field(function, "arguments").as_str() {
                        if !args.is_empty() {
                            emitted_token = true;
                        }
                        draft.arguments.push_str(args);
                    }
                    if let Some(extra) = field(call, "extra_content").as_object() {
                        draft.extra_content.extend(extra.clone());
                    }
                }
            }
        }
        if emitted_token {
            self.token_events = self.token_events.saturating_add(1);
        }
        Ok(())
    }

    /// Chunks carry no terminal event: the stream's end completes it.
    fn is_complete(&self) -> bool {
        false
    }

    /// Gemini's OpenAI-compatible stream sends in-stream `{"error": ...}`
    /// (sometimes wrapped in a single-element array, unwrapped by the caller)
    /// without a `type` field.
    fn is_failure(&self, kind: &str, event: &Value) -> bool {
        kind == "error" || event.get("error").is_some_and(|error| !error.is_null())
    }

    fn has_tool_output(&self) -> bool {
        !self.tool_calls.is_empty()
    }

    fn answer_begun(&self) -> bool {
        self.begun
    }

    fn token_events(&self) -> usize {
        self.token_events
    }

    fn tool_call_count(&self) -> usize {
        self.tool_calls.len()
    }

    fn finish(mut self: Box<Self>) -> Result<Option<Value>> {
        let Some(finish_reason) = self.finish_reason.take() else {
            return Ok(None);
        };
        let mut tool_calls_json = Vec::new();
        for (_idx, draft) in std::mem::take(&mut self.tool_calls) {
            let mut call = json!({
                "id": draft.id,
                "type": "function",
                "function": {
                    "name": draft.name,
                    "arguments": draft.arguments,
                }
            });
            if !draft.extra_content.is_empty() {
                set_field(
                    &mut call,
                    "extra_content",
                    Value::Object(draft.extra_content),
                )?;
            }
            tool_calls_json.push(call);
        }
        let mut message = json!({
            "role": "assistant",
            "content": self.text,
        });
        if !self.reasoning_text.is_empty() {
            set_field(
                &mut message,
                "reasoning_content",
                json!(self.reasoning_text),
            )?;
        }
        if !tool_calls_json.is_empty() {
            set_field(&mut message, "tool_calls", json!(tool_calls_json))?;
        }
        let mut completed = json!({
            "choices": [
                {
                    "message": message,
                    "finish_reason": finish_reason,
                }
            ],
            "usage": self.usage.take().unwrap_or(json!({
                "prompt_tokens": 0,
                "completion_tokens": 0,
            }))
        });
        if let Some(timings) = self.timings.take() {
            set_field(&mut completed, "timings", timings)?;
        }
        Ok(Some(completed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_google_error_frames_without_type_field() {
        let decoder = Events::default();
        let error_frame = json!({
            "error": {
                "code": 429,
                "message": "Resource exhausted",
                "status": "RESOURCE_EXHAUSTED"
            }
        });
        assert!(decoder.is_failure("", &error_frame));
        assert!(!decoder.is_failure("", &json!({"choices": []})));
        assert!(!decoder.is_failure("", &json!({"error": null})));
    }
}
