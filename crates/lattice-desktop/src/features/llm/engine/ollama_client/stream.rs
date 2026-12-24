//! NDJSON streaming parser and response accumulator for Ollama `/api/chat`.

use std::collections::BTreeMap;

use futures::StreamExt;

use crate::features::llm::engine::types::{
    OllamaChatMessage, OllamaChatStreamResponse, OllamaToolCall,
};
use crate::features::llm::fitting::{ResponseBudget, StreamBudget};
use crate::features::llm::resend::{HttpFailure, Verdict};
use crate::features::llm::scheduler::rejection;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionResponse, ServedTiming,
};
use lattice_core::shared::error::{AppError, Result};

use super::{network_error, OllamaClient};

/// Failure encountered while consuming an Ollama NDJSON response stream,
/// preserving the retry [`Verdict`] from transport or `HttpFailure::classify`.
#[derive(Debug)]
pub(super) struct StreamFailure {
    pub(super) verdict: Verdict,
    pub(super) error: AppError,
}

impl StreamFailure {
    fn fail(error: AppError) -> Self {
        Self {
            verdict: Verdict::Fail,
            error,
        }
    }

    /// True when the failure reflects a backend/transport outage (timeout,
    /// dropped stream, or 5xx in-stream error) rather than a client rejection
    /// or budget cap.
    pub(super) fn is_backend_failure(&self) -> bool {
        matches!(
            self.error,
            AppError::Network(_) | AppError::ServiceNotAvailable(_)
        )
    }
}

impl OllamaClient {
    pub(super) async fn read_stream(
        &self,
        response: reqwest::Response,
        budget: ResponseBudget,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> std::result::Result<CompletionResponse, StreamFailure> {
        let mut bytes = response.bytes_stream();
        let mut answer = Answer::with_budget(budget);
        while !answer.done {
            let next = tokio::time::timeout(self.stream_timeout, bytes.next())
                .await
                .map_err(|_| StreamFailure::fail(self.silent()))?;
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|err| {
                let error = network_error(err);
                let verdict = if matches!(error, AppError::Network(_)) {
                    Verdict::Resend
                } else {
                    Verdict::Fail
                };
                StreamFailure { verdict, error }
            })?;
            answer
                .budget
                .push_bytes(&chunk)
                .map_err(StreamFailure::fail)?;
            // Lines are split at the byte level, so a character divided
            // between two network chunks is decoded whole.
            while let Some(line) = answer.budget.next_line().map_err(StreamFailure::fail)? {
                answer.push_line(&line, on_text, on_reasoning)?;
            }
            answer
                .budget
                .check_pending_event(0)
                .map_err(StreamFailure::fail)?;
        }
        if !answer.done {
            // A last line the server did not terminate.
            let remaining = answer
                .budget
                .take_remainder()
                .map_err(StreamFailure::fail)?;
            answer.push_line(&remaining, on_text, on_reasoning)?;
        }
        answer.into_response().map_err(|error| {
            let verdict = if matches!(error, AppError::Network(_)) {
                Verdict::Resend
            } else {
                Verdict::Fail
            };
            StreamFailure { verdict, error }
        })
    }
}

/// The synthetic id of the `index`-th call in one reply: Ollama gives calls
/// no ids of their own.
pub(super) fn call_id(index: usize) -> String {
    format!("ollama-call-{index}")
}

/// One streamed reply as it accumulates.
pub(super) struct Answer {
    budget: StreamBudget,
    content: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, OllamaToolCall>,
    done: bool,
    done_reason: Option<String>,
    prompt_eval_count: Option<u32>,
    eval_count: Option<u32>,
    prompt_eval_duration: Option<u64>,
    eval_duration: Option<u64>,
}

impl Default for Answer {
    fn default() -> Self {
        Self::with_budget(ResponseBudget::default())
    }
}

impl Answer {
    pub(super) fn with_budget(budget: ResponseBudget) -> Self {
        Self {
            budget: budget.stream("Ollama"),
            content: String::new(),
            reasoning: String::new(),
            tool_calls: BTreeMap::new(),
            done: false,
            done_reason: None,
            prompt_eval_count: None,
            eval_count: None,
            prompt_eval_duration: None,
            eval_duration: None,
        }
    }

    pub(super) fn push_line(
        &mut self,
        line: &[u8],
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> std::result::Result<(), StreamFailure> {
        let line = line.trim_ascii();
        let line = line.strip_prefix(b"data:").map_or(line, <[u8]>::trim_ascii);
        if line.is_empty() {
            return Ok(());
        }
        let value: serde_json::Value = serde_json::from_slice(line).map_err(|_| {
            StreamFailure::fail(AppError::InvalidState(
                "Ollama returned an invalid typed stream chunk".into(),
            ))
        })?;
        // A failure after the headers arrives as a line of its own. Its text
        // can quote the prompt, so only the fact of it is reported.
        if let Some(error_value) = value.get("error") {
            let error_kind = error_value
                .get("type")
                .or_else(|| error_value.get("code"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let explicit_status = error_value
                .get("code")
                .and_then(serde_json::Value::as_u64)
                .and_then(|code| u16::try_from(code).ok());
            let message = error_value
                .as_str()
                .or_else(|| {
                    error_value
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                })
                .unwrap_or_default();
            if let Some(typed) =
                rejection::structured_output_error(error_kind, message, "Ollama", None)
            {
                return Err(StreamFailure::fail(typed));
            }
            let (verdict, error) = HttpFailure::classify(
                explicit_status,
                error_kind,
                "Ollama reported an error while generating".into(),
            );
            return Err(StreamFailure { verdict, error });
        }
        let chunk = serde_json::from_value::<OllamaChatStreamResponse>(value).map_err(|_| {
            StreamFailure::fail(AppError::InvalidState(
                "Ollama returned an invalid typed stream chunk".into(),
            ))
        })?;
        let mut emitted_token = false;
        if !chunk.message.content.is_empty() {
            emitted_token = true;
            self.content.push_str(&chunk.message.content);
            on_text(chunk.message.content).map_err(StreamFailure::fail)?;
        }
        if let Some(thinking) = chunk.message.thinking.filter(|text| !text.is_empty()) {
            emitted_token = true;
            self.reasoning.push_str(&thinking);
            on_reasoning(thinking).map_err(StreamFailure::fail)?;
        }
        for call in chunk.message.tool_calls.into_iter().flatten() {
            emitted_token = true;
            let index = call.function.index.unwrap_or_else(|| {
                self.tool_calls
                    .keys()
                    .next_back()
                    .map_or(0, |k| k.saturating_add(1))
            });
            if !self.tool_calls.contains_key(&index) {
                self.budget
                    .check_tool_calls(self.tool_calls.len() + 1)
                    .map_err(StreamFailure::fail)?;
            }
            self.tool_calls.insert(index, call);
        }
        if emitted_token {
            self.budget
                .record_token_event()
                .map_err(StreamFailure::fail)?;
        }
        if chunk.done {
            self.done = true;
            self.done_reason = chunk.done_reason;
            self.prompt_eval_count = chunk.prompt_eval_count;
            self.eval_count = chunk.eval_count;
            self.prompt_eval_duration = chunk.prompt_eval_duration;
            self.eval_duration = chunk.eval_duration;
        }
        Ok(())
    }

    /// What Ollama reported the request cost: the prompt tokens it evaluated
    /// (a prefix it reused from its cache is not counted) and the tokens it
    /// generated, each with the nanoseconds it spent. `None` when the final
    /// chunk left either out.
    fn timing(&self) -> Option<ServedTiming> {
        let seconds = |nanos: u64| nanos as f64 / 1e9;
        Some(ServedTiming {
            prompt_tokens: u64::from(self.prompt_eval_count?),
            prompt_seconds: seconds(self.prompt_eval_duration?),
            output_tokens: u64::from(self.eval_count?),
            output_seconds: seconds(self.eval_duration?),
        })
    }

    pub(super) fn into_response(self) -> Result<CompletionResponse> {
        if !self.done {
            return Err(AppError::Network(
                "Ollama typed stream ended before completion".into(),
            ));
        }
        let timing = self.timing();
        let calls: Vec<OllamaToolCall> = self.tool_calls.into_values().collect();
        let tool_calls = calls
            .iter()
            .enumerate()
            .map(|(index, call)| CompletionInput::ToolCall {
                id: call_id(index),
                name: call.function.name.clone(),
                arguments: call.function.arguments.clone(),
            })
            .collect();
        // Replayed as Ollama's own assistant message, so the calls go back in
        // its native shape with the thinking that led to them.
        let assistant = OllamaChatMessage {
            role: "assistant".into(),
            content: self.content.clone(),
            thinking: (!self.reasoning.is_empty()).then(|| self.reasoning.clone()),
            images: None,
            tool_calls: (!calls.is_empty()).then_some(calls),
            tool_name: None,
        };
        Ok(CompletionResponse {
            text: self.content,
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            tool_calls,
            input_tokens: u64::from(self.prompt_eval_count.unwrap_or(0)),
            output_tokens: u64::from(self.eval_count.unwrap_or(0)),
            finish_reason: self.done_reason.unwrap_or_else(|| "stop".into()),
            replay: vec![CompletionInput::Native {
                value: serde_json::to_value(assistant).map_err(|error| {
                    AppError::InternalError(format!("Ollama reply is not serialisable: {error}"))
                })?,
            }],
            first_token_logprobs: None,
            timing,
        })
    }
}
