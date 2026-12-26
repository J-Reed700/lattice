//! Byte-safe SSE decoder; failed or truncated generations must not look successful.

mod server_failure;
mod think_filter;

pub(crate) use server_failure::{ServerFailure, ServerTimings};
pub(crate) use think_filter::strip_unmatched_think_close;

use super::repetition::{
    has_repetition_loop_streaming, LOOP_CHECK_STRIDE_BYTES, SHINGLE_CHECK_STRIDE_BYTES,
};
use super::REASONING_KEYS;
use crate::llm::fitting::{ResponseBudget, StreamBudget};
use lattice_core::application::ports::llm_port::{first_token_logprobs, CompletionResponse};
use lattice_core::shared::error::{AppError, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use think_filter::ContentFilter;

pub(crate) struct Decoder {
    budget: StreamBudget,
    done: bool,
    /// Whether any generated output delta, tool call, or completion marker has
    /// arrived, distinguishing generation from prompt-progress frames.
    generated: bool,
    /// The failure the server reported inside the stream, when it did.
    server_failure: Option<ServerFailure>,
    /// Whether the stream was aborted after detecting a degenerate repetition loop.
    repetition_loop: bool,
    line_cut_short: bool,
    finish_reason: Option<String>,
    allow_tool_calls: bool,
    content: String,
    content_loop_checked_at: usize,
    content_filter: ContentFilter,
    /// All the reasoning, whichever key each piece came under: a server that
    /// changes key mid-stream is still writing one train of thought.
    reasoning: String,
    reasoning_loop_checked_at: usize,
    /// Reasoning received since the caller last drained it. The aggregate
    /// above becomes the response's displayable reasoning (it is not
    /// replayed); this buffer is only UI progress.
    reasoning_delta: String,
    tool_calls: BTreeMap<u64, Value>,
    usage: Value,
    /// Probabilities for the first public answer token. Hidden reasoning
    /// probabilities cannot be used as confidence in a factual verdict.
    first_logprobs: Option<Value>,
    /// The server's account of the request, from its final frame.
    timings: Option<ServerTimings>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            budget: ResponseBudget::default().stream("llama.cpp"),
            done: false,
            generated: false,
            server_failure: None,
            repetition_loop: false,
            line_cut_short: false,
            finish_reason: None,
            allow_tool_calls: false,
            content: String::new(),
            content_loop_checked_at: 0,
            content_filter: ContentFilter::default(),
            reasoning: String::new(),
            reasoning_loop_checked_at: 0,
            reasoning_delta: String::new(),
            tool_calls: BTreeMap::new(),
            usage: Value::Null,
            first_logprobs: None,
            timings: None,
        }
    }
}

impl Decoder {
    #[cfg(test)]
    pub fn for_completion() -> Self {
        Self::with_budget(ResponseBudget::default())
    }
    pub fn with_budget(budget: ResponseBudget) -> Self {
        Self {
            allow_tool_calls: true,
            budget: budget.stream("llama.cpp"),
            ..Self::default()
        }
    }
    pub fn done(&self) -> bool {
        self.done
    }
    pub fn generated(&self) -> bool {
        self.generated
    }
    /// The failure the server reported inside the stream, once [`Self::push`]
    /// has returned it as an error.
    pub fn take_server_failure(&mut self) -> Option<ServerFailure> {
        self.server_failure.take()
    }
    /// Whether [`Self::push`] aborted the stream due to a confirmed repetition loop.
    pub fn repetition_loop(&self) -> bool {
        self.repetition_loop
    }
    /// Whether the last line [`Self::flush_trailing`] read was cut before its
    /// end, as opposed to a whole line that says something wrong.
    pub fn line_cut_short(&self) -> bool {
        self.line_cut_short
    }
    pub fn take_reasoning_delta(&mut self) -> String {
        std::mem::take(&mut self.reasoning_delta)
    }
    pub fn timings(&self) -> Option<ServerTimings> {
        self.timings
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        self.budget.push_bytes(bytes)?;
        let mut text = Vec::new();
        while let Some(line) = self.budget.next_line()? {
            self.push_line(&line, &mut text)?;
            if self.done {
                break;
            }
        }
        self.budget.check_pending_event(0)?;
        Ok(text)
    }

    fn push_line(&mut self, line: &[u8], text: &mut Vec<String>) -> Result<()> {
        let line = std::str::from_utf8(line)
            .map_err(|_| AppError::InvalidState("Invalid UTF-8 in llama.cpp stream".into()))?;
        let Some(data) = line.trim().strip_prefix("data:") else {
            return Ok(());
        };
        if data.trim() == "[DONE]" {
            let tail = self.content_filter.flush();
            if !tail.is_empty() {
                self.content.push_str(&tail);
                text.push(tail);
            }
            self.done = true;
            self.generated = true;
            return Ok(());
        }
        let event: Value = serde_json::from_str(data.trim())
            .map_err(|_| AppError::InvalidState("Invalid llama.cpp stream event".into()))?;
        if let Some(error) = event.get("error") {
            // HTTP 200 can still carry a server failure inside SSE. Keep
            // its structured status; the caller sanitizes its words.
            let failure = ServerFailure::streamed(error);
            let error = failure.error(&[]);
            self.server_failure = Some(failure);
            return Err(error);
        }
        if let Some(usage) = event.get("usage").filter(|value| value.is_object()) {
            self.usage = usage.clone();
        }
        if let Some(timings) = event.get("timings").and_then(ServerTimings::from_value) {
            self.timings = Some(timings);
        }
        if let Some(choice) = event
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        {
            self.on_choice(choice, text)?;
        }
        Ok(())
    }

    fn on_choice(&mut self, choice: &Value, text: &mut Vec<String>) -> Result<()> {
        let finish_reason = choice.get("finish_reason").and_then(Value::as_str);
        if let Some(reason) = finish_reason {
            // Running out of answer room still leaves an answer. The
            // reason travels with the text so the caller decides what
            // a cut-short answer is worth; failing here threw it away.
            let expected = matches!(reason, "stop" | "length")
                || (self.allow_tool_calls && reason == "tool_calls");
            if !expected {
                return Err(AppError::InvalidState(format!(
                    "llama.cpp generation stopped: {reason}"
                )));
            }
            self.finish_reason = Some(reason.into());
            self.generated = true;
        }
        let was_empty = self.content.is_empty();
        let mut emitted_token = false;
        if let Some(content) = choice
            .pointer("/delta/content")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        {
            emitted_token = true;
            self.generated = true;
            let emitted = self.content_filter.push(content);
            if !emitted.is_empty() {
                self.content.push_str(&emitted);
                text.push(emitted);
                if check_loop(&self.content, &mut self.content_loop_checked_at, "content") {
                    self.repetition_loop = true;
                    return Err(repetition_loop_error());
                }
            }
        }
        if finish_reason.is_some() {
            let tail = self.content_filter.flush();
            if !tail.is_empty() {
                self.content.push_str(&tail);
                text.push(tail);
            }
        }
        if was_empty
            && !self.content.is_empty()
            && self.first_logprobs.is_none()
            && !REASONING_KEYS.iter().any(|key| {
                choice
                    .get("delta")
                    .and_then(|delta| delta.get(key))
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            })
        {
            self.first_logprobs = choice
                .pointer("/logprobs/content/0")
                .is_some()
                .then(|| choice.get("logprobs").cloned())
                .flatten();
        }
        // Keep the reasoning for display; the replayed turn drops it.
        // OpenAI-compatible proxies may mirror both `reasoning_content` and
        // `reasoning` in one delta; take only the first non-empty key.
        for key in REASONING_KEYS {
            if let Some(value) = choice
                .get("delta")
                .and_then(|d| d.get(key))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                emitted_token = true;
                self.generated = true;
                self.reasoning_delta.push_str(value);
                self.reasoning.push_str(value);
                if check_loop(
                    &self.reasoning,
                    &mut self.reasoning_loop_checked_at,
                    "reasoning",
                ) {
                    self.repetition_loop = true;
                    return Err(repetition_loop_error());
                }
                break;
            }
        }
        if let Some(calls) = choice
            .pointer("/delta/tool_calls")
            .and_then(Value::as_array)
        {
            self.append_tool_deltas(calls, &mut emitted_token)?;
        }
        if emitted_token {
            self.budget.record_token_event()?;
        }
        Ok(())
    }

    fn append_tool_deltas(&mut self, calls: &[Value], emitted_token: &mut bool) -> Result<()> {
        if !calls.is_empty() {
            if !self.allow_tool_calls {
                return Err(AppError::InvalidState(
                    "Unexpected llama.cpp tool call in text generation".into(),
                ));
            }
            self.generated = true;
        }
        for delta in calls {
            if delta
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "function")
            {
                return Err(AppError::InvalidState(
                    "Unsupported llama.cpp tool call type".into(),
                ));
            }
            let index = delta.get("index").and_then(Value::as_u64).ok_or_else(|| {
                AppError::InvalidState("llama.cpp returned a tool call without an index".into())
            })?;
            if !self.tool_calls.contains_key(&index) {
                self.budget.check_tool_calls(self.tool_calls.len() + 1)?;
            }
            let call = self.tool_calls.entry(index).or_insert_with(|| {
                json!({
                    "type": "function", "function": {"name": "", "arguments": ""}
                })
            });
            if let Some(id) = delta
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                let object = call
                    .as_object_mut()
                    .ok_or_else(|| AppError::InvalidState("Invalid llama.cpp tool call".into()))?;
                object.insert("id".into(), json!(id));
            }
            for key in ["name", "arguments"] {
                if let Some(fragment) = delta
                    .get("function")
                    .and_then(|f| f.get(key))
                    .and_then(Value::as_str)
                {
                    if !fragment.is_empty() {
                        *emitted_token = true;
                    }
                    let function = call
                        .get_mut("function")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| {
                            AppError::InvalidState("Invalid llama.cpp tool function".into())
                        })?;
                    if let Some(Value::String(existing)) = function.get_mut(key) {
                        existing.push_str(fragment);
                    } else {
                        function.insert(key.into(), Value::String(fragment.to_owned()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Flushes an unterminated trailing SSE line left in the buffer when the
    /// server closes the stream without a final newline.
    pub fn flush_trailing(&mut self) -> Result<Vec<String>> {
        let mut text = Vec::new();
        if !self.done && self.budget.has_buffered() {
            let line = self.budget.take_remainder()?;
            self.line_cut_short = is_cut_short(&line);
            self.push_line(&line, &mut text)?;
        }
        Ok(text)
    }

    pub fn finish(&self) -> Result<()> {
        if self.finish_reason.is_some() {
            Ok(())
        } else {
            Err(AppError::Network(
                "llama.cpp stream ended before completion".into(),
            ))
        }
    }
    pub fn into_response(mut self) -> Result<CompletionResponse> {
        let _ = self.flush_trailing()?;
        self.finish()?;
        let timings = self.timings;
        let content = if self.content_filter.closed_unmatched_think() {
            self.content.trim_end().to_owned()
        } else {
            self.content
        };
        let mut message = serde_json::Map::from_iter([
            ("role".into(), json!("assistant")),
            ("content".into(), json!(content)),
        ]);
        if let Some(key) = REASONING_KEYS
            .first()
            .filter(|_| !self.reasoning.is_empty())
        {
            message.insert((*key).into(), json!(self.reasoning));
        }
        let has_tools = !self.tool_calls.is_empty();
        if has_tools {
            message.insert(
                "tool_calls".into(),
                json!(self.tool_calls.into_values().collect::<Vec<_>>()),
            );
        }
        let public_logprobs = self.first_logprobs.as_ref().and_then(first_token_logprobs);
        let mut response = super::parse_completion_with_budget(
            json!({
                "choices": [{
                    "message": message,
                    "finish_reason": self.finish_reason.unwrap_or_else(|| if has_tools { "tool_calls" } else { "stop" }.into()),
                    "logprobs": self.first_logprobs,
                }],
                "usage": self.usage,
            }),
            self.budget.budget().max_tool_calls,
        )?;
        response.first_token_logprobs = public_logprobs;
        response.timing = timings.map(|timings| timings.served());
        Ok(response)
    }
}

/// Whether an unterminated line stops partway: its text or its JSON is not whole.
fn is_cut_short(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else {
        return true;
    };
    line.trim().strip_prefix("data:").is_some_and(|data| {
        let data = data.trim();
        data != "[DONE]" && serde_json::from_str::<serde::de::IgnoredAny>(data).is_err()
    })
}

fn check_loop(text: &str, checked_at: &mut usize, channel: &str) -> bool {
    if text.len() < checked_at.saturating_add(LOOP_CHECK_STRIDE_BYTES) {
        return false;
    }
    let check_shingles =
        (text.len() / SHINGLE_CHECK_STRIDE_BYTES) != (*checked_at / SHINGLE_CHECK_STRIDE_BYTES);
    *checked_at = text.len();
    if !has_repetition_loop_streaming(text, check_shingles) {
        return false;
    }
    tracing::warn!(
        bytes = text.len(),
        channel,
        "Aborted llama.cpp stream after detecting a degenerate repetition loop"
    );
    true
}

fn repetition_loop_error() -> AppError {
    AppError::ModelAnswerUnusable(
        "The model entered a repetition loop before finishing its answer.".into(),
    )
}
