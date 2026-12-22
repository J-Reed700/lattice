//! OpenAI's Responses stream events.

use lattice_core::shared::error::Result;
use serde_json::Value;

use super::super::EventDecoder;
use crate::features::llm::cloud::field;
use crate::features::llm::cloud::streaming::{invalid, Callback, ReasoningParts};

#[derive(Default)]
pub(super) struct Events {
    completed: Option<Value>,
    reasoning: ReasoningParts,
    begun: bool,
    has_tool_output: bool,
    token_events: usize,
    tool_calls: usize,
}

impl EventDecoder for Events {
    fn event(
        &mut self,
        event: &Value,
        kind: &str,
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<()> {
        match kind {
            "response.output_item.added" => {
                self.begun = true;
                if field(field(event, "item"), "type").as_str() == Some("function_call") {
                    self.tool_calls = self.tool_calls.saturating_add(1);
                }
            }
            "response.function_call_arguments.delta" => {
                self.begun = true;
                self.has_tool_output = true;
                if field(event, "delta")
                    .as_str()
                    .is_some_and(|delta| !delta.is_empty())
                {
                    self.token_events = self.token_events.saturating_add(1);
                }
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = field(event, "delta")
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    self.begun = true;
                    self.token_events = self.token_events.saturating_add(1);
                    on_text(text.to_owned())?;
                }
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(text) = field(event, "delta")
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    self.begun = true;
                    self.token_events = self.token_events.saturating_add(1);
                    let part = (
                        field(event, "item_id").as_str().unwrap_or("").to_owned(),
                        field(event, "summary_index").as_u64().unwrap_or(0),
                    );
                    self.reasoning.push(part, text, on_reasoning)?;
                }
            }
            "response.completed" | "response.incomplete" => {
                let response = field(event, "response");
                if !response.is_object() || !field(response, "output").is_array() {
                    return Err(invalid("missing terminal response"));
                }
                // The terminal response contains complete tool arguments,
                // encrypted reasoning, annotations and final token usage.
                self.completed = Some(response.clone());
            }
            _ => {}
        }
        Ok(())
    }

    fn is_complete(&self) -> bool {
        self.completed.is_some()
    }

    fn is_failure(&self, kind: &str, _event: &Value) -> bool {
        matches!(kind, "error" | "response.failed")
    }

    fn has_tool_output(&self) -> bool {
        self.has_tool_output
    }

    fn answer_begun(&self) -> bool {
        self.begun
    }

    fn token_events(&self) -> usize {
        self.token_events
    }

    fn tool_call_count(&self) -> usize {
        self.tool_calls
    }

    fn finish(self: Box<Self>) -> Result<Option<Value>> {
        Ok(self.completed)
    }
}
