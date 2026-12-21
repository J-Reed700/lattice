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

/// Sampling temperature below this is effectively greedy and causes retries
/// to repeat the same invalid JSON or token loop unless relaxed.
const GREEDY_TEMPERATURE_THRESHOLD: f64 = 0.2;
/// `top_k` at or below this is effectively greedy and needs relaxing on retry.
const GREEDY_TOP_K_THRESHOLD: u64 = 1;
/// Per-attempt temperature step when relaxing greedy sampling (first retry
/// steps directly to [`GREEDY_TEMPERATURE_THRESHOLD`]).
const RETRY_TEMPERATURE_STEP: f64 = GREEDY_TEMPERATURE_THRESHOLD;
/// Maximum temperature applied by retry sampling relaxation.
const RETRY_TEMPERATURE_CAP: f64 = 0.6;
/// Relaxed `top_k` applied when breaking out of greedy loops.
const RELAXED_TOP_K: u64 = 20;

/// Token history window for `repeat_last_n` when breaking a repetition loop.
const LOOP_REPEAT_LAST_N: usize = 512;
/// Base `dry_multiplier` applied on the first repetition-loop retry.
const LOOP_DRY_MULTIPLIER_BASE: f64 = 0.6;
/// Additional `dry_multiplier` per subsequent repetition-loop attempt.
const LOOP_DRY_MULTIPLIER_STEP: f64 = 0.2;
/// Maximum `dry_multiplier` applied on repetition-loop retries.
const LOOP_DRY_MULTIPLIER_CAP: f64 = 1.2;
/// Base exponent for DRY sequence penalty on repetition-loop retries.
const LOOP_DRY_BASE: f64 = 1.75;
/// Minimum verbatim span protected from DRY on plain text generation.
const LOOP_DRY_ALLOWED_LENGTH_PLAIN: usize = 10;
/// Wider verbatim span protected from DRY when JSON schema syntax repeats.
const LOOP_DRY_ALLOWED_LENGTH_STRUCTURED: usize = 24;
/// Recent tokens scanned by DRY penalty on repetition-loop retries.
const LOOP_DRY_PENALTY_LAST_N: usize = 2048;
/// Per-attempt `frequency_penalty` step on repetition-loop retries.
const LOOP_FREQUENCY_PENALTY_STEP: f64 = 0.15;
/// Maximum `frequency_penalty` applied on repetition-loop retries.
const LOOP_FREQUENCY_PENALTY_CAP: f64 = 0.6;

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
    StructuredOutputUnusable { drop_format: bool },
    DropLogprobs,
}

impl RetryKind {
    /// Rewrites `body` in place for the next retry attempt according to why
    /// the previous attempt failed. Returns `true` when the caller should
    /// retry immediately without waiting on [`Resend`] (e.g. after stripping
    /// unsupported `logprobs`).
    fn adjust(self, body: &mut Value, error: &AppError, attempt: usize) -> bool {
        match self {
            Self::RepetitionLoop => {
                if let Some(object) = body.as_object_mut() {
                    let structured = object.contains_key("response_format");
                    let allowed_length = if structured {
                        LOOP_DRY_ALLOWED_LENGTH_STRUCTURED
                    } else {
                        LOOP_DRY_ALLOWED_LENGTH_PLAIN
                    };
                    let dry_multiplier = (LOOP_DRY_MULTIPLIER_BASE
                        + LOOP_DRY_MULTIPLIER_STEP * (attempt.saturating_sub(1)) as f64)
                        .min(LOOP_DRY_MULTIPLIER_CAP);
                    let frequency_penalty = (LOOP_FREQUENCY_PENALTY_STEP * attempt as f64)
                        .min(LOOP_FREQUENCY_PENALTY_CAP);
                    object.insert("repeat_last_n".into(), json!(LOOP_REPEAT_LAST_N));
                    object.insert("frequency_penalty".into(), json!(frequency_penalty));
                    object.insert("dry_multiplier".into(), json!(dry_multiplier));
                    object.insert("dry_base".into(), json!(LOOP_DRY_BASE));
                    object.insert("dry_allowed_length".into(), json!(allowed_length));
                    object.insert("dry_penalty_last_n".into(), json!(LOOP_DRY_PENALTY_LAST_N));
                    relax_greedy_sampling(object, attempt);
                }
                false
            }
            Self::StructuredOutputUnusable { drop_format } => {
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
                    relax_greedy_sampling(object, attempt);
                    if drop_format {
                        tracing::warn!(
                            target: "lattice::structured_output_recovery",
                            attempt,
                            "llama.cpp structured_output_failed; dropping response_format and embedding schema in prompt"
                        );
                        drop_response_format_with_schema_prompt(object);
                    } else {
                        object.insert("cache_prompt".into(), json!(false));
                    }
                }
                false
            }
            Self::DropLogprobs => {
                if let Some(object) = body.as_object_mut() {
                    object.remove("logprobs");
                    object.remove("top_logprobs");
                }
                true
            }
            Self::Default => {
                if matches!(error, AppError::ServiceNotAvailable(_)) {
                    if let Some(object) = body.as_object_mut() {
                        object.insert("cache_prompt".into(), json!(false));
                    }
                }
                false
            }
        }
    }
}

/// Tracks per-request retry escalation across attempts (repeated 5xx
/// signatures, structured-output fallback progression, and logprobs removal).
struct RetryState {
    previous: Option<(Option<u16>, String)>,
    structured_output_failures: usize,
    dropped_logprobs: bool,
    one_token: bool,
}

impl RetryState {
    fn new(one_token: bool) -> Self {
        Self {
            previous: None,
            structured_output_failures: 0,
            dropped_logprobs: false,
            one_token,
        }
    }

    /// Evaluates a server-reported HTTP or SSE failure and decides whether the
    /// loop should fail permanently or retry under a specific [`RetryKind`].
    fn server_verdict(
        &mut self,
        client: &LlamaCppLlm,
        body: &Value,
        size: RequestSize,
        attempt: usize,
        failure: streaming::ServerFailure,
    ) -> std::result::Result<(AppError, Option<Duration>, RetryKind), AppError> {
        let texts = rejection::request_texts(body);
        let window = client.config.context_window;
        failure.log(&texts, attempt, size, window);
        let mut retry_kind = RetryKind::Default;
        match failure.structured_output_fault() {
            Some(rejection::StructuredOutputFault::CutOff) => {
                return Err(failure.error(&texts));
            }
            Some(rejection::StructuredOutputFault::UnusableOutput) => {
                self.structured_output_failures += 1;
                let has_response_format = body.get("response_format").is_some();
                let greedy = body.as_object().is_some_and(is_greedy_sampling);
                let drop_format = has_response_format
                    && (self.structured_output_failures >= 2
                        || failure.is_post_hoc_schema_validation_failure()
                        || !greedy);
                if self.structured_output_failures >= 3
                    || (self.structured_output_failures >= 2 && !drop_format)
                {
                    return Err(failure.error(&texts));
                }
                retry_kind = RetryKind::StructuredOutputUnusable { drop_format };
            }
            Some(rejection::StructuredOutputFault::SchemaRejected) => {
                return Err(if failure.refusal() {
                    failure.rejected(&texts, Some((size, window)), false)
                } else {
                    failure.error(&texts)
                });
            }
            None if !self.dropped_logprobs
                && body.get("logprobs").is_some()
                && failure.logprobs_unsupported() =>
            {
                self.dropped_logprobs = true;
                if !self.one_token && failure.multi_slot_logprobs_refusal() {
                    client
                        .multi_token_logprobs_refusal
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
                if self
                    .previous
                    .as_ref()
                    .is_some_and(|last| last.0 == status && last.1 == kind)
                {
                    return Err(failure.rejected(&texts, Some((size, window)), true));
                }
                self.previous = Some((status, kind.to_owned()));
            }
            None if !failure.outage() => {
                return Err(failure.error(&texts));
            }
            None => {}
        }
        Ok((failure.error(&texts), failure.retry_after, retry_kind))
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
        let one_token = fitted.ceiling() == Some(1);
        let generation = async {
            let mut state = RetryState::new(one_token);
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
                        state.server_verdict(self, &body, size, attempt, failure)?
                    }
                };
                if self.process_exited() {
                    return Err(error);
                }
                if retry_kind.adjust(&mut body, &error, attempt) {
                    continue;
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

fn is_greedy_temperature(object: &serde_json::Map<String, Value>) -> bool {
    object
        .get("temperature")
        .and_then(Value::as_f64)
        .is_some_and(|temp| temp < GREEDY_TEMPERATURE_THRESHOLD)
}

fn is_greedy_top_k(object: &serde_json::Map<String, Value>) -> bool {
    object
        .get("top_k")
        .and_then(Value::as_u64)
        .is_some_and(|top_k| top_k <= GREEDY_TOP_K_THRESHOLD)
}

fn is_greedy_sampling(object: &serde_json::Map<String, Value>) -> bool {
    is_greedy_temperature(object) || is_greedy_top_k(object)
}

fn relax_greedy_sampling(object: &mut serde_json::Map<String, Value>, attempt: usize) {
    // Greedy deterministic decoding (`temperature: 0.0, top_k: 1`) would
    // otherwise emit the exact same bad token sequence on retry.
    let retry_temp = (RETRY_TEMPERATURE_STEP * attempt as f64).min(RETRY_TEMPERATURE_CAP);
    if object
        .get("temperature")
        .and_then(Value::as_f64)
        .is_some_and(|temp| temp < retry_temp)
    {
        object.insert("temperature".into(), json!(retry_temp));
    }
    if is_greedy_top_k(object) {
        object.insert("top_k".into(), json!(RELAXED_TOP_K));
    }
}

fn drop_response_format_with_schema_prompt(object: &mut serde_json::Map<String, Value>) {
    let Some(removed) = object.remove("response_format") else {
        return;
    };
    let schema = removed
        .pointer("/json_schema/schema")
        .or_else(|| removed.get("schema"));
    let instruction = rejection::schema_in_words(schema);
    let Some(messages) = object.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    // Append to the last user message first so multi-10k-token system/user
    // prefixes remain KV-cacheable on retry; fall back to system only when
    // no user message exists.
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
        // Malformed protocol and invalid tools are permanent; a failure the
        // server reports inside SSE follows the HTTP path.
        let deltas = decoder
            .push(chunk)
            .map_err(|error| match decoder.take_server_failure() {
                Some(failure) => Failure::Server(failure),
                None if decoder.repetition_loop() => Failure::RepetitionLoop(error),
                None => Failure::Permanent(error),
            })?;
        generating |= decoder.generated();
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
    let trailing_deltas =
        decoder
            .flush_trailing()
            .map_err(|error| match decoder.take_server_failure() {
                Some(failure) => Failure::Server(failure),
                None if decoder.repetition_loop() => Failure::RepetitionLoop(error),
                // The stream was cut inside its last line, so what is wrong is
                // the missing end, which `finish` reports. A whole line that is
                // refused is as wrong as it would be anywhere else.
                None => match decoder.finish() {
                    Err(cut_short) if decoder.line_cut_short() => Failure::Retry(cut_short, None),
                    _ => Failure::Permanent(error),
                },
            })?;
    for text in trailing_deltas {
        *emitted = true;
        on_text(text).map_err(Failure::Permanent)?;
    }
    let trailing_reasoning = decoder.take_reasoning_delta();
    if !trailing_reasoning.is_empty() {
        if let Some(deliver) = on_reasoning {
            *emitted = true;
            deliver(trailing_reasoning).map_err(Failure::Permanent)?;
        }
    }
    decoder
        .finish()
        .map_err(|error| Failure::Retry(error, None))?;
    let timings = decoder.timings();
    let response = decoder.into_response().map_err(Failure::Permanent)?;
    Ok((response, timings))
}
