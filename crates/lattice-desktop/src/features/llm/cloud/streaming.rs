//! Typed cloud streams publish only displayable text through callbacks while
//! retaining the exact native completion—including opaque replay state—in the
//! returned response.
use super::protocol::{CompletionProtocol, EventDecoder};
use super::timing::StreamClock;
use super::{field, unwrap_error_reply, CompletionResponse};
use crate::features::llm::fitting::{ResponseBudget, StreamBudget};
use crate::features::llm::resend::HttpFailure;
use crate::features::llm::scheduler::rejection;
use futures::{Stream, StreamExt};
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::error::{AppError, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) type Callback<'a> = &'a (dyn Fn(String) -> Result<()> + Send + Sync);

/// Read a stream to its completion. The request went out at `sent`; unless
/// the completion carries the server's own timings, the model's first output,
/// shown or not, splits the time since into reading the prompt and writing
/// the answer.
pub(super) async fn drain<S, B, E>(
    protocol: &'static dyn CompletionProtocol,
    bytes: S,
    budget: ResponseBudget,
    stall_timeout: Duration,
    sent: Instant,
    on_text: Callback<'_>,
    on_reasoning: Callback<'_>,
) -> Result<CompletionResponse>
where
    S: Stream<Item = std::result::Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::error::Error + 'static,
{
    let mut bytes = bytes;
    let clock = StreamClock::started(sent);
    let generating = AtomicBool::new(false);
    let timed_text = |text: String| {
        generating.store(true, Ordering::Relaxed);
        on_text(text)
    };
    let timed_reasoning = |text: String| {
        generating.store(true, Ordering::Relaxed);
        on_reasoning(text)
    };
    let (on_text, on_reasoning): (Callback<'_>, Callback<'_>) = (&timed_text, &timed_reasoning);
    let mut decoder = Decoder::with_budget(protocol, budget);
    loop {
        // Silence before the first displayed delta is the model reading the
        // prompt or thinking, which a reasoning model can do for minutes with
        // nothing to send: Claude streams no thinking unless asked to, and an
        // OpenAI reasoning model without a summary sends only keepalives. That
        // wait is bounded by the turn's deadline, Stop and shutdown. Once the
        // answer is streaming, a silence this long is a stall.
        let armed = generating.load(Ordering::Relaxed) || decoder.events.has_tool_output();
        let next = if armed {
            tokio::time::timeout(stall_timeout, bytes.next())
                .await
                .map_err(|_| {
                    AppError::Network(format!(
                        "Cloud stream stalled for {}s",
                        stall_timeout.as_secs()
                    ))
                })?
        } else {
            bytes.next().await
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|error| {
            AppError::Network(format!("Cloud stream interrupted: {}", WithCauses(&error)))
        })?;
        decoder.push(chunk.as_ref(), on_text, on_reasoning)?;
        if decoder.events.answer_begun() {
            clock.began();
        }
        if decoder.events.is_complete() {
            break;
        }
    }
    let completed = decoder.into_completed(on_text, on_reasoning)?;
    let prompt_tokens = protocol.prompt_tokens_read(&completed);
    let mut response = protocol.parse_reply(completed)?;
    budget.check_tool_calls(response.tool_calls.len(), "Cloud")?;
    if response.timing.is_none() {
        response.timing = clock.timing(prompt_tokens, response.output_tokens);
    }
    Ok(response)
}

/// Splits a byte stream into server-sent events and hands each to the
/// provider's decoder.
struct Decoder {
    protocol: &'static dyn CompletionProtocol,
    budget: StreamBudget,
    events: Box<dyn EventDecoder>,
    data: String,
}

/// Joins a reasoning summary's parts with a blank line between them.
#[derive(Default)]
pub(super) struct ReasoningParts {
    part: Option<(String, u64)>,
}

impl ReasoningParts {
    pub(super) fn push(
        &mut self,
        part: (String, u64),
        text: &str,
        callback: Callback<'_>,
    ) -> Result<()> {
        if self.part.as_ref().is_some_and(|previous| previous != &part) {
            callback("\n\n".into())?;
        }
        self.part = Some(part);
        callback(text.to_owned())
    }
}

pub(super) fn invalid(detail: &str) -> AppError {
    AppError::Network(format!("Invalid cloud stream: {detail}"))
}

fn rpc_error_status(status: &str) -> Option<u16> {
    match status {
        "INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "OUT_OF_RANGE" => Some(400),
        "UNAUTHENTICATED" => Some(401),
        "PERMISSION_DENIED" => Some(403),
        "NOT_FOUND" => Some(404),
        "DEADLINE_EXCEEDED" => Some(408),
        "RESOURCE_EXHAUSTED" => Some(429),
        "INTERNAL" | "DATA_LOSS" | "UNKNOWN" => Some(500),
        "UNAVAILABLE" => Some(503),
        _ => None,
    }
}

impl Decoder {
    #[cfg(test)]
    fn new(protocol: &'static dyn CompletionProtocol) -> Self {
        Self::with_budget(protocol, ResponseBudget::default())
    }

    fn with_budget(protocol: &'static dyn CompletionProtocol, budget: ResponseBudget) -> Self {
        Self {
            protocol,
            budget: budget.stream("Cloud"),
            events: protocol.event_decoder(),
            data: String::new(),
        }
    }

    fn push(
        &mut self,
        bytes: &[u8],
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<()> {
        self.budget.push_bytes(bytes)?;
        while let Some(line) = self.budget.next_line()? {
            self.line(&line, on_text, on_reasoning)?;
            if self.events.is_complete() {
                break;
            }
        }
        self.budget.check_pending_event(self.data.len())?;
        Ok(())
    }

    fn line(
        &mut self,
        bytes: &[u8],
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<()> {
        let line = std::str::from_utf8(bytes)
            .map_err(|_| invalid("invalid UTF-8"))?
            .trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.dispatch(on_text, on_reasoning);
        }
        if let Some(data) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            self.budget.check_event_bytes(self.data.len())?;
        }
        Ok(())
    }

    fn dispatch(&mut self, on_text: Callback<'_>, on_reasoning: Callback<'_>) -> Result<()> {
        let data = std::mem::take(&mut self.data);
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let raw_event: Value =
            serde_json::from_str(&data).map_err(|_| invalid("invalid event JSON"))?;
        let event = unwrap_error_reply(&raw_event);
        let kind = field(event, "type").as_str().unwrap_or("");
        if self.events.is_failure(kind, event) {
            // Provider error text may contain the user's prompt.
            let explicit_status = event
                .pointer("/error/code")
                .or_else(|| event.pointer("/response/error/code"))
                .and_then(Value::as_u64)
                .and_then(|code| u16::try_from(code).ok())
                .or_else(|| {
                    event
                        .pointer("/error/status")
                        .and_then(Value::as_str)
                        .and_then(rpc_error_status)
                });
            let error_kind = event
                .pointer("/error/type")
                .and_then(Value::as_str)
                .or_else(|| event.pointer("/error/code").and_then(Value::as_str))
                .or_else(|| event.pointer("/error/status").and_then(Value::as_str))
                .or_else(|| {
                    event
                        .pointer("/response/error/code")
                        .and_then(Value::as_str)
                })
                .unwrap_or(kind);
            let error_message = event
                .pointer("/error/message")
                .or_else(|| event.pointer("/response/error/message"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(status) =
                explicit_status.and_then(|code| reqwest::StatusCode::from_u16(code).ok())
            {
                if self.protocol.out_of_credit(status, event) {
                    return Err(super::status_error(self.protocol, status, event));
                }
            }
            if let Some(error) = rejection::structured_output_error(
                error_kind,
                error_message,
                self.protocol.shown_name(),
                None,
            ) {
                return Err(error);
            }
            let label = if !kind.is_empty() {
                kind
            } else if !error_kind.is_empty() {
                error_kind
            } else {
                "error"
            };
            let (_, error) = HttpFailure::classify(
                explicit_status,
                error_kind,
                format!("Cloud stream failed ({label})"),
            );
            return Err(error);
        }
        self.events.event(event, kind, on_text, on_reasoning)?;
        self.budget.check_token_events(self.events.token_events())?;
        self.budget
            .check_tool_calls(self.events.tool_call_count())?;
        self.budget.check_block_count(self.events.block_count())?;
        Ok(())
    }

    #[cfg(test)]
    fn finish(
        self,
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<CompletionResponse> {
        let protocol = self.protocol;
        protocol.parse_reply(self.into_completed(on_text, on_reasoning)?)
    }

    /// The completed response in the provider's own shape, once the stream
    /// has ended.
    fn into_completed(
        mut self,
        on_text: Callback<'_>,
        on_reasoning: Callback<'_>,
    ) -> Result<Value> {
        if !self.events.is_complete() {
            let remaining = self.budget.take_remainder()?;
            self.line(&remaining, on_text, on_reasoning)?;
            self.dispatch(on_text, on_reasoning)?;
        }
        self.events
            .finish()?
            .ok_or_else(|| invalid("stream ended before completion"))
    }
}

#[cfg(test)]
mod tests;
