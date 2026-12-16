//! A request fitted to its backend's window: the one decision about thinking,
//! the one reply ceiling and the one measure of the prompt, made once before
//! admission and read by everything that follows.
//!
//! The estimate is scaled by 3/2 to size the room, since four characters a
//! token reads low on code, JSON and most non-English text and a low count
//! overruns the window. A backend with a tokenizer counts exactly when the
//! scaled estimate and the ceiling together do not fit; a backend that cannot
//! count is judged by the plain estimate. Opaque provider state is reserved at
//! admission but not counted in the prompt; pictures count by their declared
//! geometry.

use std::borrow::Cow;

use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{
    tokens_for_chars, window_refusal, CompletionInput, CompletionRequest, RequestSize,
    SamplingOverride, ThinkingMode, TEMPLATE_TOKENS_FOR_ANSWER, TEMPLATE_TOKENS_PER_MESSAGE,
};
use lattice_core::shared::error::{AppError, Result};

use super::backend::ModelBackend;

/// The margin on a text estimate that sizes the room for the reply: the
/// estimate is scaled by this fraction.
const ESTIMATE_MARGIN: usize = 3;
const ESTIMATE_MARGIN_DIVISOR: usize = 2;

/// Worst-case wire bytes per generated token for a single SSE event/line
/// (covers multi-byte or JSON-escaped token text plus its SSE JSON envelope, or
/// a terminal full-response event such as OpenAI's `response.completed`).
const STREAM_EVENT_BYTES_PER_TOKEN: usize = 256;

/// Worst-case wire bytes per generated token across an entire response stream
/// (covers per-token SSE framing plus terminal summary or signature echoes).
const STREAM_RESPONSE_BYTES_PER_TOKEN: usize = 512;

/// Worst-case JSON bytes per generated token in a single non-streamed response.
const WHOLE_RESPONSE_BYTES_PER_TOKEN: usize = 256;

/// Fixed per-response protocol envelope bytes (usage, timings, `message_start`,
/// first-token `top_logprobs`, prompt-progress frames, and base reasoning
/// signatures or encrypted state) independent of small `max_tokens`.
const BASE_RESPONSE_ENVELOPE_BYTES: usize = 32 * 1024;

/// Minimum output tokens consumed by one tool call in model output
/// (call wrapper/marker + tool name + `{}` argument braces).
const MIN_TOKENS_PER_TOOL_CALL: usize = 4;

/// Default token budget when a stream decoder is constructed without a
/// [`Fitted`] request (matches `LLMSettingsDto::default().max_tokens`).
const DEFAULT_RESPONSE_BUDGET_TOKENS: u32 = 128_000;

/// Stream and response bounds derived from a request's output token budget so
/// malformed or runaway responses cannot grow memory without bound while valid
/// large-budget generations are never clipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResponseBudget {
    /// Maximum token-bearing delta events (`content`, `reasoning`, or tool
    /// call `name`/`arguments`): each such event carries at least one token.
    pub(crate) max_token_events: usize,
    /// Maximum bytes for a single SSE line/event buffer before `\n` or dispatch.
    pub(crate) max_event_bytes: usize,
    /// Maximum total wire bytes accepted across a streamed response.
    pub(crate) max_stream_bytes: usize,
    /// Maximum bytes accepted for a non-streamed JSON completion body.
    pub(crate) max_whole_bytes: usize,
    /// Maximum distinct tool calls accepted in one completion round.
    pub(crate) max_tool_calls: usize,
}

impl ResponseBudget {
    /// Derive stream and response bounds from an `output_tokens` budget.
    pub(crate) fn for_tokens(output_tokens: u32) -> Self {
        let tokens = usize::try_from(output_tokens.max(1)).unwrap_or(usize::MAX);
        Self {
            max_token_events: tokens,
            max_event_bytes: BASE_RESPONSE_ENVELOPE_BYTES
                .saturating_add(tokens.saturating_mul(STREAM_EVENT_BYTES_PER_TOKEN)),
            max_stream_bytes: BASE_RESPONSE_ENVELOPE_BYTES
                .saturating_add(tokens.saturating_mul(STREAM_RESPONSE_BYTES_PER_TOKEN)),
            max_whole_bytes: BASE_RESPONSE_ENVELOPE_BYTES
                .saturating_add(tokens.saturating_mul(WHOLE_RESPONSE_BYTES_PER_TOKEN)),
            max_tool_calls: (tokens / MIN_TOKENS_PER_TOOL_CALL).max(1),
        }
    }

    pub(crate) fn stream(self, backend: &'static str) -> StreamBudget {
        StreamBudget::new(backend, self)
    }

    pub(crate) fn over_whole_bytes(self, backend: &str) -> AppError {
        AppError::AnswerOverBudget(format!(
            "{backend} response exceeds output budget size limit"
        ))
    }

    pub(crate) fn check_tool_calls(self, count: usize, backend: &str) -> Result<()> {
        if count > self.max_tool_calls {
            return Err(AppError::AnswerOverBudget(format!(
                "{backend} tool call count exceeds output budget"
            )));
        }
        Ok(())
    }
}

impl Default for ResponseBudget {
    fn default() -> Self {
        Self::for_tokens(DEFAULT_RESPONSE_BUDGET_TOKENS)
    }
}

/// Stateful guard enforcing [`ResponseBudget`] across streamed byte counting,
/// line splitting with the event cap, token-event counting, and tool-call
/// counting for all three backends.
#[derive(Debug, Default)]
pub(crate) struct StreamBudget {
    backend: &'static str,
    budget: ResponseBudget,
    buffer: Vec<u8>,
    /// Read cursor into `buffer` so multi-line chunks split in O(N) instead of
    /// O(N²) front-draining `memmove`s.
    cursor: usize,
    received_bytes: usize,
    token_events: usize,
}

impl StreamBudget {
    pub(crate) fn new(backend: &'static str, budget: ResponseBudget) -> Self {
        Self {
            backend,
            budget,
            buffer: Vec::new(),
            cursor: 0,
            received_bytes: 0,
            token_events: 0,
        }
    }

    pub(crate) fn budget(&self) -> ResponseBudget {
        self.budget
    }

    fn pending(&self) -> &[u8] {
        self.buffer.get(self.cursor..).unwrap_or_default()
    }

    fn compact_if_needed(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if self.cursor >= self.buffer.len() {
            self.buffer.clear();
            self.cursor = 0;
        } else if self.cursor >= 4096 && self.cursor.saturating_mul(2) >= self.buffer.len() {
            self.buffer.drain(..self.cursor);
            self.cursor = 0;
        }
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.received_bytes = self.received_bytes.saturating_add(bytes.len());
        if self.received_bytes > self.budget.max_stream_bytes {
            return Err(AppError::AnswerOverBudget(format!(
                "{} response exceeds output budget size limit",
                self.backend
            )));
        }
        self.compact_if_needed();
        self.buffer.extend_from_slice(bytes);
        Ok(())
    }

    /// Consumes the next newline-terminated line if complete, failing if the
    /// line exceeds `max_event_bytes`.
    pub(crate) fn next_line(&mut self) -> Result<Option<Vec<u8>>> {
        let pending = self.pending();
        let Some(end) = pending.iter().position(|b| *b == b'\n') else {
            return Ok(None);
        };
        if end + 1 > self.budget.max_event_bytes {
            return Err(self.event_over_budget());
        }
        let line = pending.get(..=end).unwrap_or_default().to_vec();
        self.cursor += end + 1;
        self.compact_if_needed();
        Ok(Some(line))
    }

    /// Checks that any buffered incomplete line (plus optional accumulated SSE
    /// `extra_bytes`) stays within `max_event_bytes`.
    pub(crate) fn check_pending_event(&self, extra_bytes: usize) -> Result<()> {
        self.check_event_bytes(self.pending().len().saturating_add(extra_bytes))
    }

    /// Checks that an accumulated event payload length stays within `max_event_bytes`.
    pub(crate) fn check_event_bytes(&self, len: usize) -> Result<()> {
        if len > self.budget.max_event_bytes {
            return Err(self.event_over_budget());
        }
        Ok(())
    }

    /// Drains any remaining unterminated bytes at stream end after verifying
    /// they fit within `max_event_bytes`.
    pub(crate) fn take_remainder(&mut self) -> Result<Vec<u8>> {
        self.check_pending_event(0)?;
        let out = self.pending().to_vec();
        self.buffer.clear();
        self.cursor = 0;
        Ok(out)
    }

    pub(crate) fn has_buffered(&self) -> bool {
        !self.pending().is_empty()
    }

    /// Records one token-bearing event and checks `max_token_events`.
    pub(crate) fn record_token_event(&mut self) -> Result<()> {
        self.token_events = self.token_events.saturating_add(1);
        self.check_token_events(self.token_events)
    }

    /// Checks an externally tracked token-event count against `max_token_events`.
    pub(crate) fn check_token_events(&self, count: usize) -> Result<()> {
        if count > self.budget.max_token_events {
            return Err(AppError::AnswerOverBudget(format!(
                "{} stream token event count exceeds output budget",
                self.backend
            )));
        }
        Ok(())
    }

    /// Checks the accumulated tool-call count against `max_tool_calls`.
    pub(crate) fn check_tool_calls(&self, count: usize) -> Result<()> {
        self.budget.check_tool_calls(count, self.backend)
    }

    /// Checks content block count against `max_token_events + 2`.
    pub(crate) fn check_block_count(&self, count: usize) -> Result<()> {
        if count > self.budget.max_token_events.saturating_add(2) {
            return Err(AppError::AnswerOverBudget(format!(
                "{} content block count exceeds output budget",
                self.backend
            )));
        }
        Ok(())
    }

    fn event_over_budget(&self) -> AppError {
        AppError::AnswerOverBudget(format!(
            "{} event exceeds output budget size limit",
            self.backend
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Thinking {
    Off,
    On,
    /// The request leaves it to the model and nothing says what this model does.
    Unknown,
}

impl Thinking {
    pub(crate) fn is_on(self) -> bool {
        self == Self::On
    }

    /// Whether thinking is spent out of the reply ceiling, so an answer's cap
    /// must not cut it.
    pub(crate) fn counts_toward_the_ceiling(self) -> bool {
        self != Self::Off
    }
}

impl From<ThinkingMode> for Thinking {
    fn from(mode: ThinkingMode) -> Self {
        match mode {
            ThinkingMode::On => Self::On,
            ThinkingMode::Off => Self::Off,
        }
    }
}

/// What a backend knows of the most it can write in one reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputLimits {
    ceiling: Option<u32>,
}

impl OutputLimits {
    pub(crate) fn known(ceiling: u32) -> Self {
        Self {
            ceiling: Some(ceiling),
        }
    }

    pub(crate) fn of(ceiling: Option<u32>) -> Self {
        Self { ceiling }
    }

    /// The reply ceiling before the window is considered: the request's own
    /// cap within the model's ceiling; the model's ceiling alone when it
    /// thinks, since thinking counts toward it; `None` when neither is known.
    pub(crate) fn wanted(self, request: &CompletionRequest, thinking: Thinking) -> Option<u32> {
        let own = request.max_output_tokens().filter(|cap| *cap > 0);
        match (own, self.ceiling) {
            _ if thinking.counts_toward_the_ceiling() => self.ceiling,
            (Some(own), Some(model)) => Some(own.min(model)),
            (own, model) => own.or(model),
        }
    }
}

/// The reply ceiling cut to the room the window leaves.
fn cut(wanted: Option<u32>, room: u32) -> Option<u32> {
    wanted.map(|wanted| wanted.min(room))
}

/// How a prompt measured: its tokens, pictures included, and whether the
/// backend's tokenizer counted its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptMeasure {
    pub(crate) tokens: usize,
    pub(crate) counted_exactly: bool,
}

/// A request measured against its backend's window, with everything the
/// backend sends decided. Only [`fit`] makes one.
pub(crate) struct Fitted<'r> {
    request: &'r CompletionRequest,
    thinking: Thinking,
    ceiling: Option<u32>,
    prompt: PromptMeasure,
    room: u32,
    window: u32,
    opaque_tokens: usize,
    slot: Option<u32>,
}

impl<'r> Fitted<'r> {
    pub(crate) fn request(&self) -> &'r CompletionRequest {
        self.request
    }

    pub(crate) fn thinking(&self) -> Thinking {
        self.thinking
    }

    /// Caller-requested sampling resolved for the model's actual thinking
    /// state: explicit `request.sampling` wins except greedy `deterministic()`
    /// when thinking is on (which causes `<think>` loops); `non_thinking_sampling`
    /// supplies deterministic decoding only when the backend has thinking off.
    pub(crate) fn effective_sampling(&self) -> Option<SamplingOverride> {
        let explicit = self.request.sampling.filter(|sampling| {
            !(self.thinking.is_on() && *sampling == SamplingOverride::deterministic())
        });
        explicit.or_else(|| {
            (!self.thinking.counts_toward_the_ceiling())
                .then_some(self.request.non_thinking_sampling)
                .flatten()
        })
    }

    /// The reply ceiling to send, cut to the room.
    pub(crate) fn ceiling(&self) -> Option<u32> {
        self.ceiling
    }

    /// Output token budget governing stream and response bounds: the sent
    /// ceiling when known, otherwise the remaining room within the window.
    pub(crate) fn output_budget_tokens(&self) -> u32 {
        self.ceiling
            .unwrap_or_else(|| self.room.min(self.window))
            .max(1)
    }

    /// Stream and non-streamed response bounds derived from
    /// [`Self::output_budget_tokens`].
    pub(crate) fn response_budget(&self) -> ResponseBudget {
        ResponseBudget::for_tokens(self.output_budget_tokens())
    }

    /// The llama-server slot the scheduler admitted the request to.
    pub(crate) fn slot(&self) -> Option<u32> {
        self.slot
    }

    /// What the request asks of the window.
    pub(crate) fn size(&self) -> RequestSize {
        RequestSize {
            prompt_tokens: self.prompt.tokens,
            counted_exactly: self.prompt.counted_exactly,
            output_tokens: self.ceiling.unwrap_or(0),
            image_tokens: self.request.image_tokens(),
            image_count: self.request.image_count(),
        }
    }

    /// What admission reserves: the measured prompt, the opaque provider
    /// state, and the reply ceiling, or the whole room where there is none.
    pub(crate) fn reservation(&self) -> usize {
        let output = self.ceiling.unwrap_or(self.room);
        self.prompt
            .tokens
            .saturating_add(self.opaque_tokens)
            .saturating_add(usize::try_from(output).unwrap_or(usize::MAX))
    }

    /// This request pinned to the slot it was admitted to.
    pub(crate) fn in_slot(self, slot: Option<u32>) -> Self {
        Self { slot, ..self }
    }
}

/// How a backend's tokens are counted.
#[async_trait]
pub(crate) trait TokenCounter: Send + Sync {
    fn chars_per_token(&self) -> f64;
    /// The backend's own count of `text`, where it has a tokenizer and it answered.
    async fn exact(&self, text: &str) -> Option<usize>;
}

/// How the request's prompt measures against the backend's window, or, before
/// it is queued, the refusal of a prompt that leaves no room. The answer's
/// size is a ceiling, so nothing else is refused.
pub(crate) async fn fit<'r>(
    backend: &dyn ModelBackend,
    counter: &dyn TokenCounter,
    request: &'r CompletionRequest,
) -> Result<Fitted<'r>> {
    let thinking = backend.thinking(request);
    let wanted = backend.output_limits().wanted(request, thinking);
    let window = backend.window();
    let ratio = counter.chars_per_token();
    let image_tokens = request.image_tokens();
    let estimate = tokens_for_chars(
        prompt_texts(request).map(|text| text.chars().count()).sum(),
        ratio,
    );
    let fixed = TEMPLATE_TOKENS_PER_MESSAGE
        .saturating_mul(request.input().len())
        .saturating_add(TEMPLATE_TOKENS_FOR_ANSWER)
        .saturating_add(image_tokens);
    let plain = PromptMeasure {
        tokens: estimate.saturating_add(fixed),
        counted_exactly: false,
    };
    let margined =
        (estimate.saturating_mul(ESTIMATE_MARGIN) / ESTIMATE_MARGIN_DIVISOR).saturating_add(fixed);
    let reply = usize::try_from(wanted.unwrap_or(0).max(1)).unwrap_or(usize::MAX);
    let opaque_tokens = tokens_for_chars(native_chars(request), ratio);
    let mut prompt = if margined.saturating_add(opaque_tokens).saturating_add(reply) <= window {
        plain
    } else {
        match counter.exact(&prompt_text(request)).await {
            Some(exact) => PromptMeasure {
                tokens: exact.saturating_add(fixed),
                counted_exactly: opaque_tokens == 0,
            },
            None => plain,
        }
    };
    if opaque_tokens > 0 {
        prompt.counted_exactly = false;
    }
    let used = prompt.tokens.saturating_add(opaque_tokens);
    if used >= window {
        return Err(window_refusal(
            backend.model_name(),
            RequestSize {
                prompt_tokens: used,
                counted_exactly: prompt.counted_exactly,
                output_tokens: 0,
                image_tokens,
                image_count: request.image_count(),
            },
            window,
        ));
    }
    let room = u32::try_from(window - used).unwrap_or(u32::MAX);
    Ok(Fitted {
        request,
        thinking,
        ceiling: cut(wanted, room),
        prompt,
        room,
        window: u32::try_from(window).unwrap_or(u32::MAX),
        opaque_tokens,
        slot: None,
    })
}

/// Characters a request puts in front of the model: every message, call and
/// result, plus the tool schemas, which are read like any other prompt text,
/// plus opaque provider state, which takes room however it is counted.
pub(crate) fn prompt_chars(request: &CompletionRequest) -> usize {
    let text: usize = prompt_texts(request).map(|text| text.chars().count()).sum();
    text + native_chars(request)
}

/// Characters of opaque provider state in a request, which are not prompt text.
fn native_chars(request: &CompletionRequest) -> usize {
    request
        .input()
        .iter()
        .map(|item| match item {
            CompletionInput::Native { value } => value.to_string().chars().count(),
            _ => 0,
        })
        .sum()
}

/// The text a tokenizer reads in a request: every message with its role,
/// every call and result, then the tool schemas. Opaque provider state
/// (signed reasoning) and pictures' bytes are not text and are left out; a
/// picture's alt stands in for it.
fn prompt_texts(request: &CompletionRequest) -> impl Iterator<Item = Cow<'_, str>> {
    let input = request.input().iter().flat_map(|item| match item {
        CompletionInput::Message { role, content } => {
            vec![
                Cow::Borrowed(role.as_str()),
                Cow::Borrowed(content.as_str()),
            ]
        }
        CompletionInput::ToolCall {
            name, arguments, ..
        } => vec![
            Cow::Borrowed(name.as_str()),
            Cow::Owned(arguments.to_string()),
        ],
        CompletionInput::Multimodal { role, .. } => vec![Cow::Borrowed(role.as_str()), item.text()],
        CompletionInput::ToolResult { output, .. } => vec![Cow::Borrowed(output.as_str())],
        CompletionInput::Native { .. } => Vec::new(),
    });
    let tools = request.tools().iter().flat_map(|tool| {
        [
            Cow::Borrowed(tool.name.as_str()),
            Cow::Borrowed(tool.description.as_str()),
            Cow::Owned(tool.parameters.to_string()),
        ]
    });
    input.chain(tools)
}

/// [`prompt_texts`] as one text, for a tokenizer to count.
fn prompt_text(request: &CompletionRequest) -> String {
    prompt_texts(request).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
pub(crate) use support::{PortBackend, SendUnscheduled, Sent};

#[cfg(test)]
mod support {
    use std::sync::Arc;

    use async_trait::async_trait;
    use lattice_core::application::ports::llm_port::{
        CompletionRequest, CompletionResponse, LLMPort, RequestSize,
    };
    use lattice_core::application::services::model_contract::shape::Schema;
    use lattice_core::domain::models::vision::VisionGeometry;
    use lattice_core::shared::error::Result;

    use super::{cut, Fitted, OutputLimits, PromptMeasure, Thinking};
    use crate::features::llm::backend::{
        ignore_retry, ModelBackend, Progress, RetrySink, TextSink,
    };

    impl<'r> Fitted<'r> {
        /// The backend's decision and first-stage ceiling, no window: what
        /// `body(&request)` computes today.
        pub(crate) fn uncut(backend: &dyn ModelBackend, request: &'r CompletionRequest) -> Self {
            let thinking = backend.thinking(request);
            Self {
                request,
                thinking,
                ceiling: backend.output_limits().wanted(request, thinking),
                prompt: PromptMeasure {
                    tokens: 0,
                    counted_exactly: false,
                },
                room: u32::MAX,
                window: u32::try_from(backend.window()).unwrap_or(u32::MAX),
                opaque_tokens: 0,
                slot: None,
            }
        }

        /// As `uncut`, after a prompt of `prompt` that leaves `room`.
        pub(crate) fn with_room(
            backend: &dyn ModelBackend,
            request: &'r CompletionRequest,
            prompt: PromptMeasure,
            room: u32,
        ) -> Self {
            let thinking = backend.thinking(request);
            let wanted = backend.output_limits().wanted(request, thinking);
            Self {
                request,
                thinking,
                ceiling: cut(wanted, room),
                prompt,
                room,
                window: u32::try_from(backend.window()).unwrap_or(u32::MAX),
                opaque_tokens: 0,
                slot: None,
            }
        }

        /// What a backend was handed, for a test double to record.
        pub(crate) fn sent(&self) -> Sent {
            Sent {
                request: self.request.clone(),
                ceiling: self.ceiling,
                size: self.size(),
                room: self.room,
                slot: self.slot,
            }
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) struct Sent {
        pub request: CompletionRequest,
        pub ceiling: Option<u32>,
        pub size: RequestSize,
        pub room: u32,
        pub slot: Option<u32>,
    }

    /// Lets a backend's own tests call `client.complete(&request)` as before,
    /// unscheduled.
    #[async_trait]
    pub(crate) trait SendUnscheduled: ModelBackend + Sized {
        async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
            self.send(&Fitted::uncut(self, request), Progress::None)
                .await
        }

        async fn complete_with_progress(
            &self,
            request: &CompletionRequest,
            on_text: &TextSink<'_>,
        ) -> Result<CompletionResponse> {
            let progress = Progress::Streamed {
                on_text,
                on_reasoning: None,
                on_retry: None,
            };
            self.send(&Fitted::uncut(self, request), progress).await
        }

        async fn complete_with_retry_progress(
            &self,
            request: &CompletionRequest,
            on_text: &TextSink<'_>,
            on_retry: &RetrySink<'_>,
        ) -> Result<CompletionResponse> {
            let progress = Progress::Streamed {
                on_text,
                on_reasoning: None,
                on_retry: Some(on_retry),
            };
            self.send(&Fitted::uncut(self, request), progress).await
        }

        async fn complete_with_reasoning_progress(
            &self,
            request: &CompletionRequest,
            on_text: &TextSink<'_>,
            on_reasoning: &TextSink<'_>,
            on_retry: &RetrySink<'_>,
        ) -> Result<CompletionResponse> {
            let progress = Progress::Streamed {
                on_text,
                on_reasoning: Some(on_reasoning),
                on_retry: Some(on_retry),
            };
            self.send(&Fitted::uncut(self, request), progress).await
        }
    }

    impl<T: ModelBackend> SendUnscheduled for T {}

    /// A port double behind the scheduler: thinking Off, ceiling unknown,
    /// `send` mapped back to the four port methods.
    pub(crate) struct PortBackend(pub Arc<dyn LLMPort>);

    #[async_trait]
    impl ModelBackend for PortBackend {
        fn model_name(&self) -> &str {
            self.0.model_name()
        }

        fn provider_name(&self) -> &str {
            self.0.provider_name()
        }

        fn window(&self) -> usize {
            self.0.max_context_tokens()
        }

        fn thinking(&self, _request: &CompletionRequest) -> Thinking {
            Thinking::Off
        }

        fn output_limits(&self) -> OutputLimits {
            OutputLimits::of(None)
        }

        fn supports_tool_calling(&self) -> bool {
            self.0.supports_tool_calling()
        }

        fn vision(&self) -> Option<VisionGeometry> {
            self.0.vision()
        }

        fn keeps_read_prompts(&self) -> bool {
            self.0.keeps_read_prompts()
        }

        fn enforces(&self, schema: &Schema) -> bool {
            self.0.enforces(schema)
        }

        fn is_alive(&self) -> bool {
            self.0.is_alive()
        }

        async fn is_ready(&self) -> Result<bool> {
            self.0.is_ready().await
        }

        async fn send(
            &self,
            fitted: &Fitted<'_>,
            progress: Progress<'_>,
        ) -> Result<CompletionResponse> {
            let request = fitted.request();
            match progress {
                Progress::None => self.0.complete(request).await,
                Progress::Streamed {
                    on_text,
                    on_reasoning: None,
                    on_retry: None,
                } => self.0.complete_with_progress(request, on_text).await,
                Progress::Streamed {
                    on_text,
                    on_reasoning: None,
                    on_retry: Some(on_retry),
                } => {
                    self.0
                        .complete_with_retry_progress(request, on_text, on_retry)
                        .await
                }
                Progress::Streamed {
                    on_text,
                    on_reasoning: Some(on_reasoning),
                    on_retry,
                } => {
                    self.0
                        .complete_with_reasoning_progress(
                            request,
                            on_text,
                            on_reasoning,
                            on_retry.unwrap_or(&ignore_retry),
                        )
                        .await
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
