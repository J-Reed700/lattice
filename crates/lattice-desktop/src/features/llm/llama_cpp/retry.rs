//! Retry generation only: never execute tools or persist an unfinished attempt.
//!
//! An outage is retried under the backends' shared rule (`llm::resend`). A
//! server failure is retried once with a fresh prompt cache; the same failure
//! on the same request a second time is deterministic and ends as
//! [`AppError::ModelRejected`], as does a server's refusal of the request
//! itself.
use super::*;
use crate::features::llm::fitting::{Fitted, ResponseBudget};
use crate::features::llm::resend::Resend;
use crate::features::llm::scheduler::rejection;
use lattice_core::application::ports::llm_port::RequestSize;

/// Floor on how long a bundled server may take to send its first frame while
/// it loads the model or prefills; cold Windows Vulkan can take 10s and more.
/// [`prefill_allowance`] adds time for the prompt on top.
pub(super) const FIRST_FRAME_FLOOR: Duration = Duration::from_secs(60);

/// llama-server's default logical batch. With `return_progress` it reports
/// after each batch it processes, so one batch is the most prompt that can
/// pass between two frames however long the prompt is.
pub(super) const PREFILL_BATCH_TOKENS: usize = 2048;

/// Slowest prefill rate the allowance plans for, below what a CPU-only box
/// manages on a near-full RAG prompt.
pub(super) const PREFILL_FLOOR_TOKENS_PER_SEC: usize = 20;

/// How long a bundled server may stay silent before it starts generating:
/// the floor plus one batch of the prompt the fit measured at the slowest
/// prefill rate.
/// Progress frames restart the wait, so it only has to cover the gap between
/// two of them — or, from a server that sends none, the whole prompt, which is
/// why short prompts are not given the full batch.
///
/// Pictures are counted by their declared tokens, never their bytes, and on
/// top of the batch: the server encodes each picture whole before it reports
/// progress on the text after it.
pub(super) fn prefill_allowance(size: &RequestSize) -> Duration {
    let text_tokens = size.prompt_tokens.saturating_sub(size.image_tokens);
    let tokens = text_tokens
        .min(PREFILL_BATCH_TOKENS)
        .saturating_add(size.image_tokens);
    FIRST_FRAME_FLOOR + Duration::from_secs((tokens / PREFILL_FLOOR_TOKENS_PER_SEC) as u64)
}

/// Enum arrays longer than this (such as large pointer-handle lists already
/// shown inline in the prompt) are elided when embedding a fallback schema so
/// structural keys stay readable without duplicating hundreds of handle IDs.
const MAX_FALLBACK_SCHEMA_ENUM: usize = 12;

pub(super) enum Failure {
    Retry(AppError, Option<Duration>),
    RepetitionLoop(AppError),
    Permanent(AppError),
    /// The server reported a failure, in an HTTP status or inside the stream.
    Server(streaming::ServerFailure),
}

#[derive(Clone, Copy)]
enum RetryKind {
    Default,
    RepetitionLoop,
    StructuredOutputUnusable,
    DropLogprobs,
}

/// Tells prompt-processing events apart from generated tokens so that only the
/// latter arms stall detection. Classification only; the decoder owns parsing,
/// and anything it will reject is reported as generation rather than excused.
#[derive(Default)]
pub(crate) struct ProgressWatch {
    partial: Vec<u8>,
}

impl ProgressWatch {
    pub(crate) fn carries_generated_delta(&mut self, chunk: &[u8]) -> bool {
        self.partial.extend_from_slice(chunk);
        let mut generated = false;
        while let Some(end) = self.partial.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            let Ok(line) = std::str::from_utf8(&line) else {
                return true;
            };
            let Some(data) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                return true;
            }
            let Ok(event) = serde_json::from_str::<Value>(data) else {
                return true;
            };
            let Some(choice) = event
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|choices| choices.first())
            else {
                continue;
            };
            let delta = choice.get("delta").unwrap_or(&Value::Null);
            generated |= choice
                .get("finish_reason")
                .is_some_and(|reason| !reason.is_null())
                || ["content", "reasoning_content", "reasoning"]
                    .iter()
                    .any(|key| {
                        delta
                            .get(key)
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                    })
                || delta
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(|calls| !calls.is_empty());
        }
        generated
    }
}

impl LlamaCppLlm {
    pub(super) async fn complete_reliably(
        &self,
        fitted: &Fitted<'_>,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: Option<&(dyn Fn(String) -> Result<()> + Send + Sync)>,
        on_retry: Option<&(dyn Fn(usize) -> Result<()> + Send + Sync)>,
    ) -> Result<CompletionResponse> {
        let request = fitted.request();
        // Failed drafts and partial tool calls must never enter history.
        let mut body = self.body(fitted)?;
        let size = fitted.size();
        let window = self.config.context_window;
        tracing::info!(
            model = %self.config.model,
            prompt_tokens = size.prompt_tokens,
            counted_exactly = size.counted_exactly,
            output_reserved = size.output_tokens,
            window,
            slot = fitted.slot(),
            "llm.request"
        );
        let first_frame = self.config.prefill_guard.then(|| prefill_allowance(&size));
        let deadline = request
            .wall_clock_budget()
            .map(|budget| tokio::time::Instant::now() + budget);
        let budget = fitted.response_budget();
        let generation = async {
            // The last server failure's status and error type, to know the
            // same failure when it comes back.
            let mut previous: Option<(Option<u16>, String)> = None;
            let mut structured_output_failures: usize = 0;
            let mut dropped_logprobs = false;
            let mut resend = Resend::new("llama.cpp", deadline, on_retry);
            loop {
                let attempt = resend.attempt();
                let mut emitted = false;
                let outcome = self
                    .attempt(
                        &body,
                        budget,
                        first_frame,
                        on_text,
                        on_reasoning,
                        &mut emitted,
                    )
                    .await;
                let (error, retry_after, retry_kind) = match outcome {
                    Ok(response) => return Ok(response),
                    Err(Failure::Permanent(error)) => return Err(error),
                    Err(Failure::Retry(error, retry_after)) => {
                        (error, retry_after, RetryKind::Default)
                    }
                    Err(Failure::RepetitionLoop(error)) => (error, None, RetryKind::RepetitionLoop),
                    Err(Failure::Server(failure)) => {
                        let texts = rejection::request_texts(&body);
                        failure.log(&texts, attempt, size, window);
                        let mut retry_kind = RetryKind::Default;
                        match failure.structured_output_fault() {
                            Some(rejection::StructuredOutputFault::CutOff) => {
                                return Err(failure.error(&texts));
                            }
                            Some(rejection::StructuredOutputFault::UnusableOutput) => {
                                structured_output_failures += 1;
                                let can_drop_response_format = structured_output_failures == 2
                                    && body.get("response_format").is_some();
                                if structured_output_failures >= 3
                                    || (structured_output_failures >= 2
                                        && !can_drop_response_format)
                                {
                                    return Err(failure.error(&texts));
                                }
                                retry_kind = RetryKind::StructuredOutputUnusable;
                            }
                            Some(rejection::StructuredOutputFault::SchemaRejected) => {
                                return Err(if failure.refusal() {
                                    failure.rejected(&texts, Some((size, window)), false)
                                } else {
                                    failure.error(&texts)
                                });
                            }
                            None if !dropped_logprobs
                                && body.get("logprobs").is_some()
                                && failure.logprobs_unsupported() =>
                            {
                                dropped_logprobs = true;
                                if body.get("max_tokens").and_then(Value::as_u64) != Some(1)
                                    && failure.multi_slot_logprobs_refusal()
                                {
                                    self.multi_token_logprobs_refusal
                                        .arm(std::time::Instant::now());
                                    tracing::warn!(
                                        reason = "the server allows logprobs only with max_tokens 1 (--parallel > 1)",
                                        interval_secs = super::logprobs_refusal::REFUSAL_MEMORY.as_secs(),
                                        "llama.cpp refused logprobs on a multi-token request; multi-token requests skip logprobs (claim-verification confidence unavailable) until the interval lapses"
                                    );
                                } else {
                                    tracing::info!(
                                        "llama.cpp rejected logprobs on this request; retrying without logprobs"
                                    );
                                }
                                retry_kind = RetryKind::DropLogprobs;
                            }
                            None if failure.refusal() => {
                                return Err(failure.rejected(&texts, Some((size, window)), false));
                            }
                            None if failure.server_error() => {
                                let (status, kind) = failure.signature();
                                if previous
                                    .as_ref()
                                    .is_some_and(|last| last.0 == status && last.1 == kind)
                                {
                                    return Err(failure.rejected(
                                        &texts,
                                        Some((size, window)),
                                        true,
                                    ));
                                }
                                previous = Some((status, kind.to_owned()));
                            }
                            None if !failure.outage() => {
                                return Err(failure.error(&texts));
                            }
                            None => {}
                        }
                        (failure.error(&texts), failure.retry_after, retry_kind)
                    }
                };
                if self.process_exited() {
                    return Err(error);
                }
                // A failed inference may leave unusable server-side prompt
                // state. Reprocess the same complete input on the next attempt;
                // do not repeat a broken cached prefix. Network outages and
                // rate limits keep cache reuse. Confirmed repetition loops add
                // DRY + frequency penalty to break out of the cycle; server-side
                // structured-output JSON failures never add DRY or frequency
                // penalties (which distort repeated JSON syntax tokens), instead
                // disabling prompt caching, relaxing greedy sampling, and
                // falling back to an unconstrained schema-in-prompt retry if the
                // grammar/parser fails twice in a row.
                match retry_kind {
                    RetryKind::RepetitionLoop => {
                        if let Some(object) = body.as_object_mut() {
                            let structured = object.contains_key("response_format");
                            let allowed_length = if structured { 24 } else { 10 };
                            let dry_multiplier =
                                (0.6 + 0.2 * (attempt.saturating_sub(1)) as f64).min(1.2);
                            let frequency_penalty = (0.15 * attempt as f64).min(0.6);
                            object.insert("repeat_last_n".into(), json!(512));
                            object.insert("frequency_penalty".into(), json!(frequency_penalty));
                            object.insert("dry_multiplier".into(), json!(dry_multiplier));
                            object.insert("dry_base".into(), json!(1.75));
                            object.insert("dry_allowed_length".into(), json!(allowed_length));
                            object.insert("dry_penalty_last_n".into(), json!(2048));
                            relax_greedy_sampling(object, attempt);
                        }
                    }
                    RetryKind::StructuredOutputUnusable => {
                        if let Some(object) = body.as_object_mut() {
                            for key in [
                                "repeat_last_n",
                                "frequency_penalty",
                                "dry_multiplier",
                                "dry_base",
                                "dry_allowed_length",
                                "dry_penalty_last_n",
                            ] {
                                object.remove(key);
                            }
                            object.insert("cache_prompt".into(), json!(false));
                            relax_greedy_sampling(object, attempt);
                            if structured_output_failures >= 2
                                && object.contains_key("response_format")
                            {
                                tracing::warn!(
                                    target: "lattice::structured_output_recovery",
                                    attempt,
                                    "llama.cpp structured_output_failed persisted; dropping response_format and embedding schema in prompt"
                                );
                                drop_response_format_with_schema_prompt(object);
                            }
                        }
                    }
                    RetryKind::DropLogprobs => {
                        if let Some(object) = body.as_object_mut() {
                            object.remove("logprobs");
                            object.remove("top_logprobs");
                        }
                        continue;
                    }
                    RetryKind::Default => {
                        if matches!(error, AppError::ServiceNotAvailable(_)) {
                            if let Some(object) = body.as_object_mut() {
                                object.insert("cache_prompt".into(), json!(false));
                            }
                        }
                    }
                }
                // Dropping this future cancels both the request and backoff.
                resend.after(error, retry_after, emitted).await?;
            }
        };
        request.within_time_budget(generation).await.map_err(|_| {
            AppError::ServiceNotAvailable("llama.cpp generation exceeded its time budget".into())
        })?
    }

    async fn attempt(
        &self,
        body: &Value,
        budget: ResponseBudget,
        first_frame: Option<Duration>,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: Option<&(dyn Fn(String) -> Result<()> + Send + Sync)>,
        emitted: &mut bool,
    ) -> std::result::Result<CompletionResponse, Failure> {
        let send = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .json(body)
            .send();
        // The server may hold the headers until its first frame.
        let response = match first_frame {
            Some(wait) => tokio::time::timeout(wait, send)
                .await
                .map_err(|_| silent(wait))?,
            None => send.await,
        }
        .map_err(|error| Failure::Retry(network_error(error), None))?;
        let response = server_status(response).await.map_err(Failure::Server)?;
        let (response, timings) = read_stream(
            response.bytes_stream(),
            budget,
            Patience {
                first_frame,
                stall: self.config.stall_timeout,
            },
            network_error,
            on_text,
            on_reasoning,
            emitted,
        )
        .await?;
        log_served(body, timings);
        // The same request would hit the same limit again; retrying only
        // spends the budget several times over. Return AnswerCutOff (not
        // InvalidState/Fault) so contract-level cut-off recovery can react,
        // and never discard valid tool_calls emitted before hitting length.
        if response.finish_reason == "length"
            && response.text.trim().is_empty()
            && response.tool_calls.is_empty()
        {
            let budget = body.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
            return Err(Failure::Permanent(AppError::AnswerCutOff(format!(
                "the model used its whole answer budget of {budget} tokens before writing an \
                 answer (llama.cpp stopped: length); the prompt was {} tokens of the configured \
                 context window of {}",
                response.input_tokens, self.config.context_window
            ))));
        }
        if response.text.trim().is_empty() && response.tool_calls.is_empty() {
            return Err(Failure::Retry(AppError::Network(
                "llama.cpp returned no public answer or tool calls (empty or reasoning-only response)".into()
            ), None));
        }
        Ok(response)
    }
}

/// How long a stream may go quiet.
#[derive(Clone, Copy)]
pub(super) struct Patience {
    /// Before generation starts: the first-frame allowance a bundled server
    /// is held to, or `None` to wait as long as the time budget allows.
    pub first_frame: Option<Duration>,
    /// Once generation has started: silence for this long is a stall.
    pub stall: Duration,
}

/// One line per answered request: how much of the prompt the server reused
/// from its cache, how much it evaluated, and how fast it generated. This is
/// the measurement for keeping a conversation's prefix byte-stable; a server
/// that reports no timings logs nothing.
fn log_served(body: &Value, timings: Option<streaming::ServerTimings>) {
    let Some(timings) = timings else { return };
    let prompt_tokens = timings.cached_prompt_tokens + timings.evaluated_prompt_tokens;
    // Read before the macro: its expansion brings tracing's own `Value` into scope.
    let tool_choice = body.get("tool_choice").and_then(Value::as_str);
    let thinking = body
        .pointer("/chat_template_kwargs/enable_thinking")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let slot = body.get("id_slot").and_then(Value::as_u64);
    tracing::info!(
        cached_prompt_tokens = timings.cached_prompt_tokens,
        evaluated_prompt_tokens = timings.evaluated_prompt_tokens,
        cached_share = format!(
            "{:.2}",
            timings.cached_prompt_tokens as f64 / prompt_tokens.max(1) as f64
        ),
        prompt_ms = timings.prompt_ms.round() as u64,
        generated_tokens = timings.generated_tokens,
        tokens_per_second = format!("{:.1}", timings.generated_per_second),
        tools = body.get("tools").is_some(),
        tool_choice = tool_choice.unwrap_or("auto"),
        thinking,
        slot,
        "llama.cpp request served"
    );
}

fn relax_greedy_sampling(object: &mut serde_json::Map<String, Value>, attempt: usize) {
    // Greedy deterministic decoding (`temperature: 0.0, top_k: 1`) would
    // otherwise emit the exact same bad token sequence on retry.
    let retry_temp = (0.2 * attempt as f64).min(0.6);
    if object
        .get("temperature")
        .and_then(Value::as_f64)
        .is_some_and(|temp| temp < retry_temp)
    {
        object.insert("temperature".into(), json!(retry_temp));
    }
    if object
        .get("top_k")
        .and_then(Value::as_u64)
        .is_some_and(|top_k| top_k <= 1)
    {
        object.insert("top_k".into(), json!(20));
    }
}

fn compact_fallback_schema(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Array(items)) = map.get("enum") {
                if items.len() > MAX_FALLBACK_SCHEMA_ENUM {
                    map.remove("enum");
                }
            }
            for child in map.values_mut() {
                compact_fallback_schema(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                compact_fallback_schema(item);
            }
        }
        _ => {}
    }
}

fn drop_response_format_with_schema_prompt(object: &mut serde_json::Map<String, Value>) {
    let Some(removed) = object.remove("response_format") else {
        return;
    };
    let schema_text = removed
        .pointer("/json_schema/schema")
        .or_else(|| removed.get("schema"))
        .and_then(|schema| {
            let mut compact = schema.clone();
            compact_fallback_schema(&mut compact);
            serde_json::to_string(&compact).ok()
        });
    let instruction = match schema_text {
        Some(schema_text) => format!(
            "Respond with a single valid JSON object matching this JSON schema (no markdown fences or commentary):\n{schema_text}"
        ),
        None => "Respond with a single valid JSON object matching the requested fields (no markdown fences or commentary).".to_owned(),
    };
    let Some(messages) = object.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    if let Some(text) = messages.iter_mut().find_map(|message| {
        if message.get("role").and_then(Value::as_str) == Some("system") {
            match message.get_mut("content") {
                Some(Value::String(text)) => Some(text),
                _ => None,
            }
        } else {
            None
        }
    }) {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&instruction);
        return;
    }
    if let Some(user_message) = messages
        .iter_mut()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    {
        match user_message.get_mut("content") {
            Some(Value::String(text)) => {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&instruction);
                return;
            }
            Some(Value::Array(parts)) => {
                parts.push(json!({"type": "text", "text": instruction}));
                return;
            }
            _ => {}
        }
    }
    messages.insert(0, json!({"role": "system", "content": instruction}));
}

fn silent(wait: Duration) -> Failure {
    Failure::Permanent(AppError::ServiceNotAvailable(format!(
        "llama-server sent nothing for {}s before starting its answer",
        wait.as_secs()
    )))
}

/// Read one streamed attempt to its end, handing text and reasoning to the
/// callbacks as they arrive.
///
/// Prompt-progress events prove the server is working and must not make the
/// request less patient than silence would, so before generation each frame
/// restarts the first-frame wait. Once a generated delta arrives, silence is
/// a stall.
pub(super) async fn read_stream<S, B, E>(
    mut bytes: S,
    budget: ResponseBudget,
    patience: Patience,
    transport_error: fn(E) -> AppError,
    on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
    on_reasoning: Option<&(dyn Fn(String) -> Result<()> + Send + Sync)>,
    emitted: &mut bool,
) -> std::result::Result<(CompletionResponse, Option<streaming::ServerTimings>), Failure>
where
    S: futures::Stream<Item = std::result::Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
{
    let mut decoder = streaming::Decoder::with_budget(budget);
    let mut generating = false;
    let mut watch = ProgressWatch::default();
    loop {
        let next = if generating {
            tokio::time::timeout(patience.stall, bytes.next())
                .await
                .map_err(|_| {
                    Failure::Retry(
                        AppError::Network(format!(
                            "llama.cpp stopped streaming for {}s",
                            patience.stall.as_secs()
                        )),
                        None,
                    )
                })?
        } else if let Some(wait) = patience.first_frame {
            tokio::time::timeout(wait, bytes.next())
                .await
                .map_err(|_| silent(wait))?
        } else {
            bytes.next().await
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|error| Failure::Retry(transport_error(error), None))?;
        let chunk = chunk.as_ref();
        generating |= watch.carries_generated_delta(chunk);
        // Malformed protocol and invalid tools are permanent; a failure the
        // server reports inside SSE follows the HTTP path.
        let deltas = decoder
            .push(chunk)
            .map_err(|error| match decoder.take_server_failure() {
                Some(failure) => Failure::Server(failure),
                None if decoder.repetition_loop() => Failure::RepetitionLoop(error),
                None => Failure::Permanent(error),
            })?;
        for text in deltas {
            *emitted = true;
            on_text(text).map_err(Failure::Permanent)?;
        }
        let reasoning = decoder.take_reasoning_delta();
        if !reasoning.is_empty() {
            if let Some(deliver) = on_reasoning {
                *emitted = true;
                deliver(reasoning).map_err(Failure::Permanent)?;
            }
        }
        if decoder.done() {
            break;
        }
    }
    decoder
        .finish()
        .map_err(|error| Failure::Retry(error, None))?;
    let timings = decoder.timings();
    let response = decoder.into_response().map_err(Failure::Permanent)?;
    Ok((response, timings))
}
