//! LLM interaction port for the application layer.
//!
//! One call shape for every provider: a typed [`CompletionRequest`] in, a
//! [`CompletionResponse`] out. The request carries role-bearing messages,
//! native tool calls and results, a response schema, sampling, an output cap,
//! a time budget and the scheduling fields (priority, cancellation, cache
//! key); the response carries the answer, any displayable reasoning, tool
//! calls, usage, the finish reason and the items that replay this turn.
//!
//! Callers with only a prompt and "Role: content" context use
//! [`complete_text`](crate::application::services::completion_input::complete_text).
//!
//! # Implementations
//!
//! - `ScheduledLlm` - admits each call through its backend's scheduler and
//!   sends it to the backend, which is one of:
//!   - `LlamaCppLlm` - llama-server, bundled or remote
//!   - `OllamaClient` - Ollama's native `/api/chat`
//!   - `CloudLlm` - OpenAI Responses, Anthropic Messages and Google

use crate::application::contracts::settings::LLMSettingsDto;
use crate::application::services::model_contract::shape::Schema;
use crate::domain::models::model_ref::{CloudProvider, ModelRef};
use crate::domain::models::vision::VisionGeometry;
use crate::shared::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::time::Duration;

mod grammar;
mod multimodal;
mod pace;
mod requests;
mod tools;
mod window;

#[cfg(any(test, feature = "test-support"))]
pub use grammar::largest_repetition_bound;
pub use grammar::GRAMMAR_REPETITION_LIMIT;
pub use multimodal::{ContentPart, ImagePart};
pub use pace::{Pace, ServedTiming};
pub use requests::RequestLoad;
pub use tools::{invalid_tool_arguments, invalid_tool_call_problem, tool_specs};
pub use window::{window_refusal, RequestSize};

/// Lazily resolves an optional model without exposing the application's container.
pub type OptionalLlmLoader = std::sync::Arc<
    dyn Fn() -> futures::future::BoxFuture<'static, Result<Option<std::sync::Arc<dyn LLMPort>>>>
        + Send
        + Sync,
>;

/// Wall-clock allowance for one completion, across retries, when the caller sets none.
pub const DEFAULT_COMPLETION_TIME_BUDGET: Duration = Duration::from_secs(10 * 60);

/// Characters per token assumed until a backend has reported real usage.
/// English prose tokenizes near four; code, numbers and other scripts run
/// lower, which is what calibration against reported usage corrects.
pub const DEFAULT_CHARS_PER_TOKEN: f64 = 4.0;

/// Tokens a chat template adds around each message, on top of its text: a
/// ChatML-style template wraps a message in about five special tokens
/// (`<|im_start|>`, the role, a newline, `<|im_end|>`, a newline). Eight
/// covers those with room to spare. Every exact count of a prompt adds it, so
/// a request measured before it is built and the gate that sends it agree.
pub const TEMPLATE_TOKENS_PER_MESSAGE: usize = 8;

/// Tokens a chat template adds to open the answer: about six for the
/// assistant header and an empty think block. Sixteen covers those with room
/// to spare.
pub const TEMPLATE_TOKENS_FOR_ANSWER: usize = 16;

/// Tokens in `chars` characters at `chars_per_token`, rounded up.
pub fn tokens_for_chars(chars: usize, chars_per_token: f64) -> usize {
    if chars == 0 {
        return 0;
    }
    let ratio = if chars_per_token.is_finite() && chars_per_token > 0.0 {
        chars_per_token
    } else {
        DEFAULT_CHARS_PER_TOKEN
    };
    (chars as f64 / ratio).ceil() as usize
}

/// Estimated tokens in `text`, for code with no model port in reach. With a
/// port, use [`TokenCounting::count_tokens`]: it is calibrated against the backend.
pub fn estimate_tokens(text: &str) -> usize {
    tokens_for_chars(text.chars().count(), DEFAULT_CHARS_PER_TOKEN)
}

/// Characters a `tokens` budget can safely hold: three quarters of what the
/// ratio predicts, so a character budget under-fills on densely tokenized text
/// rather than overflowing the window it was derived from.
pub fn chars_within_tokens(tokens: usize, chars_per_token: f64) -> usize {
    const UNDER_FILL: f64 = 0.75;
    let ratio = if chars_per_token.is_finite() && chars_per_token > 0.0 {
        chars_per_token
    } else {
        DEFAULT_CHARS_PER_TOKEN
    };
    (tokens as f64 * ratio * UNDER_FILL) as usize
}

/// Who is waiting on a model call. When a backend is busy, a higher priority
/// is admitted first; equal priorities are served in arrival order.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum InferencePriority {
    /// Batch generation nobody is watching token by token: lessons,
    /// assessments, practice, study material.
    #[default]
    Background,
    /// Upkeep that keeps later turns good: memory consolidation, summaries,
    /// corpus labels, chat starters.
    Maintenance,
    /// Checking claims an answer or a lesson already made.
    Verification,
    /// A person is waiting on this call: a chat turn and everything inside it.
    Interactive,
}

/// Tool definition for LLM function calling.
///
/// Provider-agnostic representation of a callable function.
/// Infrastructure adapters convert this to provider-specific formats.
///
/// The registry's [`contracts::tools::ToolDefinition`](crate::application::contracts::tools::ToolDefinition)
/// names the schema `input_schema` on the frontend; this one names it
/// `parameters`, and is persisted that way with each research job. `From`
/// converts the registry's into this one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Function name (e.g., "semantic_search")
    pub name: String,
    /// Human-readable description
    pub description: String,
    /// JSON Schema for parameters
    pub parameters: serde_json::Value,
}

/// Core LLM completion execution and readiness probe.
///
/// Simple completion callers that only execute requests and check service
/// readiness depend on `CompletionPort` rather than the full [`LLMPort`]
/// supertrait.
#[async_trait]
pub trait CompletionPort: Send + Sync {
    /// One completion. Native tool IDs and results, usage, the finish reason
    /// and the provider's replay items all survive the round trip.
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse>;

    /// Deliver public answer text as it arrives while retaining the complete
    /// native tool response. Providers without streaming keep the default.
    async fn complete_with_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        let response = self.complete(request).await?;
        if !response.text.is_empty() {
            on_text(response.text.clone())?;
        }
        Ok(response)
    }

    /// A retry discards the previous attempt's public draft. Callers must reset
    /// their display before accepting subsequent text; tool calls remain provisional
    /// until the returned completion has been validated.
    async fn complete_with_retry_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        _on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        self.complete_with_progress(request, on_text).await
    }

    /// Deliver public answer text and provider-supplied reasoning as they
    /// arrive. The reasoning callback receives text deltas, never encrypted or
    /// otherwise opaque provider state. Implementations without a reasoning
    /// stream fall back to delivering the completed reasoning once.
    async fn complete_with_reasoning_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        let response = self
            .complete_with_retry_progress(request, on_text, on_retry)
            .await?;
        if let Some(reasoning) = response.reasoning.as_ref().filter(|text| !text.is_empty()) {
            on_reasoning(reasoning.clone())?;
        }
        Ok(response)
    }

    /// Whether the service is ready to answer: `Ok(false)` when it is not
    /// (model not loaded, server unreachable), `Err` when the check itself
    /// failed.
    async fn is_ready(&self) -> Result<bool>;
}

/// Read-only model identity, context window, and declared capability flags.
///
/// Capability inspectors, window guards, and tool builders depend on
/// `ModelCapabilities` without pulling in completion, telemetry, or cache
/// controls.
pub trait ModelCapabilities: Send + Sync {
    /// The name of the underlying model (e.g. "llama3.1:8b", "claude-sonnet"),
    /// for logs and diagnostics.
    fn model_name(&self) -> &str;

    /// The context window, in tokens, that prompt and answer share.
    fn max_context_tokens(&self) -> usize;

    /// Whether this backend accepts `tools` and returns native tool calls.
    ///
    /// Default: `false` (conservative -- an unknown model template may render
    /// tool traffic as text).
    fn supports_tool_calling(&self) -> bool {
        false
    }

    /// Whether this backend holds an answer to `schema` as written.
    fn enforces(&self, schema: &Schema) -> bool;

    /// The geometry this model's vision encoder was declared with, or `None`
    /// for a model that cannot see. Declared (catalog, Settings, provider
    /// default), never probed.
    fn vision(&self) -> Option<VisionGeometry> {
        None
    }

    /// Whether this model thinks before every answer whatever the request
    /// asks, so a request needs no step of its own to reason first.
    ///
    /// Default: `false`.
    fn thinks_before_answering(&self) -> bool {
        false
    }

    /// Whether this backend can think natively on demand (`ThinkingMode::On`)
    /// for structured reasoning calls instead of running a separate prose-draft step.
    fn supports_native_thinking(&self) -> bool {
        self.thinks_before_answering()
    }

    /// Whether this backend is verified to support turn-scoped interleaved
    /// thinking across tool rounds AND thinking with `tool_choice: none` on
    /// the answering round (without writing tool calls as text, as Qwen 3.5
    /// templates do when thinking is active alongside tool definitions).
    ///
    /// Default: `false` (conservative — holds tool rounds off and withdraws
    /// tools on a thinking answering round unless explicitly supported).
    fn supports_interleaved_tool_thinking(&self) -> bool {
        false
    }

    /// The provider behind this port (e.g. "ollama", "llamacpp",
    /// "local-sidecar"), for logs and diagnostics.
    ///
    /// Default: "unknown"
    fn provider_name(&self) -> &str {
        "unknown"
    }
}

/// Token estimation and backend-native exact token counting.
///
/// Prompt packagers, context assemblers, and budget helpers depend only on
/// `TokenCounting` rather than full inference completion.
#[async_trait]
pub trait TokenCounting: Send + Sync {
    /// Characters per token this backend's tokenizer averages.
    ///
    /// Starts at [`DEFAULT_CHARS_PER_TOKEN`]; a scheduled backend calibrates it
    /// against the prompt tokens the server reports.
    fn chars_per_token(&self) -> f64 {
        DEFAULT_CHARS_PER_TOKEN
    }

    /// Estimate the number of tokens in a text string.
    ///
    /// Used for context window management: `ceil(chars / chars_per_token)`.
    /// An approximation; [`Self::count_tokens_exact`] asks the backend's own
    /// tokenizer where one is reachable.
    fn count_tokens(&self, text: &str) -> usize {
        tokens_for_chars(text.chars().count(), self.chars_per_token())
    }

    /// Tokens in `text` as the backend's own tokenizer counts them, where it
    /// can be asked; otherwise the estimate. [`Self::counts_tokens_exactly`]
    /// says which.
    ///
    /// For budget decisions that are final, not for every count: it may cost
    /// a round trip to the server.
    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        Ok(self.count_tokens(text))
    }

    /// Whether [`Self::count_tokens_exact`] reaches a real tokenizer.
    fn counts_tokens_exactly(&self) -> bool {
        false
    }
}

/// Runtime backend liveness, measured throughput pace, and scheduler load.
pub trait BackendTelemetry: Send + Sync {
    /// Whether the process behind this port is still there to answer. Cheap:
    /// no network round trip. The role caches drop a port that says no, so a
    /// local server that crashed is started again on the next request instead
    /// of failing every turn until restart. Remote and in-process ports have
    /// nothing of their own to die and stay `true`.
    fn is_alive(&self) -> bool {
        true
    }

    /// How fast this backend reads a prompt and writes an answer, measured
    /// from the timing it reported on the app's own requests. `None` until
    /// it has reported enough to measure, and for a backend that reports
    /// none. A port that wraps another forwards it.
    fn pace(&self) -> Option<Pace> {
        None
    }

    /// The requests its backend is running and holding now, as the app's
    /// scheduler in front of it counts them. `None` for a port with no
    /// scheduler of its own. A port that wraps another forwards it.
    fn requests(&self) -> Option<RequestLoad> {
        None
    }
}

/// Typed prompt-cache lease guard held by [`CacheHold`].
///
/// Dropping a `CacheLease` releases the underlying backend cache hold (for
/// example, a llama-server slot reservation), without erasing types behind
/// `dyn Any`.
pub trait CacheLease: Send + Sync {}

/// A hold from [`PromptCacheControl::hold_cache`]; dropping it lets the hold go.
pub struct CacheHold {
    _lease: Box<dyn CacheLease>,
}

impl CacheHold {
    pub fn new(lease: impl CacheLease + 'static) -> Self {
        Self {
            _lease: Box::new(lease),
        }
    }
}

/// Prompt KV-cache slot pinning and prefix-reuse control.
pub trait PromptCacheControl: Send + Sync {
    /// Keeps the cached prompt of requests sent under `key` for the caller
    /// until the hold drops, where the backend keeps prompts per slot: work
    /// nobody waits on runs elsewhere or after. Every request the holder sends
    /// meanwhile must be interactive. `None` where there is nothing to keep.
    /// A port that wraps another forwards it.
    fn hold_cache(&self, _key: &str) -> Option<CacheHold> {
        None
    }

    /// Whether the backend keeps a prompt it has read, free, for later
    /// requests that begin with it: a llama-server's slot. A hybrid model's
    /// server resumes only from a checkpoint near the end of a prompt it has
    /// read, so requests that share a head read it alone first. A port that
    /// wraps another forwards it.
    fn keeps_read_prompts(&self) -> bool {
        false
    }
}

/// Full-stack port for LLM generation, composing the orthogonal sub-traits
/// [`CompletionPort`], [`ModelCapabilities`], [`TokenCounting`],
/// [`BackendTelemetry`], and [`PromptCacheControl`].
///
/// Implementations must be thread-safe, report the window they were started
/// with, and fail a request rather than truncate it silently. Narrow consumers
/// should depend only on the orthogonal sub-trait(s) they actually use.
pub trait LLMPort:
    CompletionPort + ModelCapabilities + TokenCounting + BackendTelemetry + PromptCacheControl
{
}

impl<T> LLMPort for T where
    T: CompletionPort + ModelCapabilities + TokenCounting + BackendTelemetry + PromptCacheControl
{
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CompletionInput {
    /// Opaque provider output replayed unchanged, including signed reasoning state.
    Native {
        value: serde_json::Value,
    },
    Message {
        role: String,
        content: String,
    },
    /// A message with pictures. Only `role == "user"` may carry images; every
    /// adapter refuses any other role with `AppError::InvalidInput`.
    Multimodal {
        role: String,
        parts: Vec<ContentPart>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        id: String,
        output: String,
    },
}

/// Sampling for one request, overriding the provider's configured defaults.
///
/// Most callers want the model the user tuned. A classifier does not: a verdict
/// or a label is a decision about evidence, and sampling one from a soft
/// distribution makes the same input answerable two ways on two turns. Fields
/// left `None` keep the provider's own setting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SamplingOverride {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<i32>,
    /// A flat penalty on every token already in the recent window. Greedy
    /// decoding still takes the argmax of the penalised logits, so a verdict
    /// whose label word the prompt just listed would be pushed off it.
    #[serde(default)]
    pub presence_penalty: Option<f32>,
}

impl SamplingOverride {
    /// Greedy decoding: the same prompt returns the same answer every time.
    pub fn deterministic() -> Self {
        Self {
            temperature: Some(0.0),
            top_p: Some(1.0),
            top_k: Some(1),
            presence_penalty: Some(0.0),
        }
    }

    /// Whether this override asks for anything at all.
    pub fn is_empty(&self) -> bool {
        self.temperature.is_none()
            && self.top_p.is_none()
            && self.top_k.is_none()
            && self.presence_penalty.is_none()
    }
}

/// Whether a model with a switchable thinking phase thinks before it answers.
///
/// Local chat templates disagree on their own default (the official Qwen 3.5
/// 9B template thinks unless told not to, the 2B does not, Laguna does not),
/// so a request always says which it wants rather than inheriting whichever
/// default the GGUF happens to carry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    /// Answer directly. A provider that grades reasoning still applies an
    /// explicit `reasoning_effort` level.
    #[default]
    Off,
    /// Think first (including turn-scoped interleaved thinking across tool
    /// rounds on models whose template supports it).
    On,
}

/// Who decides whether a model thinks: each request, or the model itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingPolicy {
    /// Each request's [`ThinkingMode`], held off while tools can be called
    /// (conservative default: prevents Qwen 3.5 and similar chat templates
    /// from stalling or leaking tool calls inside thinking blocks).
    #[default]
    PerRequest,
    /// Explicit opt-in for models verified to support turn-scoped interleaved
    /// thinking across tool rounds without grammar/template conflicts. Still
    /// downgraded to [`Self::PerRequest`] for any Qwen 3.5 model via
    /// [`Self::mode_for_model`].
    InterleavedTools,
    /// Every request thinks, tool rounds and utility calls included. For a
    /// model whose output breaks with thinking off: Laguna XS 2.1 repeats one
    /// special token until the output limit.
    AlwaysOn,
    /// No request thinks.
    AlwaysOff,
}

/// Whether `model_name` identifies any Qwen 3.5 model (across all parameter
/// sizes and providers — both llama.cpp and Ollama). Qwen 3.5 chat templates
/// conflict with thinking during tool rounds and emit tool calls as plain
/// text when `tool_choice: "none"` is sent with thinking enabled.
pub fn is_qwen35_model(model_name: &str) -> bool {
    let lower = model_name.to_ascii_lowercase();
    lower.contains("qwen3.5") || lower.contains("qwen3_5") || lower.contains("qwen-3.5")
}

/// Default per-round thinking token cap for tool-capable rounds under
/// [`ThinkingPolicy::InterleavedTools`], the policy a model opts in to.
///
/// Rationale: empirical multi-seed debugging evals showed verbose local
/// reasoning models (e.g. Qwen 3.8 27B at ~8K chars/turn and Mistral 5 Nano at
/// ~13K chars/turn) stalling in runaway thinking loops while tools are offered
/// (before emitting a search call), whereas concise models (e.g. Glimmer 1.5 at
/// ~700 chars/turn) stay far below 3,072 tokens. Applied whenever
/// `request.may_call_tools()` is true, which includes an answer the model writes
/// while tools are still offered; only a round whose tools were withdrawn is
/// uncapped. That is why [`ThinkingPolicy::AlwaysOn`] never gets this cap: there
/// the user, or a model that breaks with thinking off, asked for full thinking,
/// and most of its answers are written in rounds that offer tools. Callers
/// sending to a finite `max_tokens` ceiling must still clamp this budget below
/// `max_tokens` so visible output / tool calls retain headroom.
pub const INTERLEAVED_TOOL_ROUND_REASONING_BUDGET_TOKENS: u32 = 3072;

impl ThinkingPolicy {
    /// This policy, unless it leaves the choice to each request; then `fallback`.
    pub fn or(self, fallback: Self) -> Self {
        match self {
            Self::PerRequest => fallback,
            pinned => pinned,
        }
    }

    /// The mode `request` is sent with under this policy.
    pub fn mode_for(self, request: &CompletionRequest) -> ThinkingMode {
        match self {
            Self::AlwaysOn => ThinkingMode::On,
            Self::AlwaysOff => ThinkingMode::Off,
            Self::InterleavedTools => request.thinking,
            Self::PerRequest
                if request.thinking == ThinkingMode::On && !request.may_call_tools() =>
            {
                ThinkingMode::On
            }
            Self::PerRequest => ThinkingMode::Off,
        }
    }

    /// The mode `request` is sent with for `model_name`, ensuring every Qwen
    /// 3.5 model (all sizes, all providers) holds thinking off on tool rounds
    /// even if [`Self::InterleavedTools`] was requested.
    pub fn mode_for_model(self, model_name: &str, request: &CompletionRequest) -> ThinkingMode {
        if matches!(self, Self::InterleavedTools) && is_qwen35_model(model_name) {
            Self::PerRequest.mode_for(request)
        } else {
            self.mode_for(request)
        }
    }

    /// The per-round hidden thinking token cap for `request` on `model_name`,
    /// or `None` when thinking is off or unrestricted.
    ///
    /// An explicit [`CompletionRequest::reasoning_budget_tokens`] always wins
    /// when thinking is enabled; otherwise only [`Self::InterleavedTools`] bounds
    /// tool-capable rounds (`request.may_call_tools()`) to
    /// [`INTERLEAVED_TOOL_ROUND_REASONING_BUDGET_TOKENS`]. [`Self::AlwaysOn`]
    /// thinks without a cap.
    pub fn reasoning_budget_for_model(
        self,
        model_name: &str,
        request: &CompletionRequest,
    ) -> Option<u32> {
        if self.mode_for_model(model_name, request) != ThinkingMode::On {
            return None;
        }
        if let Some(budget) = request.reasoning_budget_tokens {
            return Some(budget.get());
        }
        if matches!(self, Self::InterleavedTools) && request.may_call_tools() {
            return Some(INTERLEAVED_TOOL_ROUND_REASONING_BUDGET_TOKENS);
        }
        None
    }
}

impl ThinkingMode {
    /// The mode for an answer round: `On` only when the user asked for a
    /// thinking answer and the request cannot call tools.
    pub fn for_answer(answer_thinking: bool, request: &CompletionRequest) -> Self {
        if answer_thinking && !request.may_call_tools() {
            Self::On
        } else {
            Self::Off
        }
    }

    /// The mode for one turn round when the user enabled thinking: allows
    /// interleaved thinking on tool rounds ONLY when the active backend
    /// explicitly supports it (`interleaved_tools == true`); otherwise holds
    /// tool rounds off like [`Self::for_answer`].
    pub fn for_round(
        answer_thinking: bool,
        interleaved_tools: bool,
        request: &CompletionRequest,
    ) -> Self {
        if answer_thinking && (interleaved_tools || !request.may_call_tools()) {
            Self::On
        } else {
            Self::Off
        }
    }
}

/// The reasoning effort every structured answer is asked with: the lowest
/// setting every adapter accepts (Ollama refuses anything below "low").
pub const ANSWER_EFFORT: &str = "low";

pub use crate::application::services::model_contract::request::CompletionRequest;

/// Tool-use policy for one request, mirroring the OpenAI `tool_choice` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    Auto,
    None,
    Required,
}

impl CompletionRequest {
    pub fn effective_time_budget(&self) -> Duration {
        self.time_budget.unwrap_or(DEFAULT_COMPLETION_TIME_BUDGET)
    }

    pub fn wall_clock_budget(&self) -> Option<Duration> {
        (!self.no_time_limit).then(|| self.effective_time_budget())
    }

    pub async fn within_time_budget<F: std::future::Future>(
        &self,
        work: F,
    ) -> std::result::Result<F::Output, tokio::time::error::Elapsed> {
        match self.wall_clock_budget() {
            Some(budget) => tokio::time::timeout(budget, work).await,
            None => Ok(work.await),
        }
    }

    /// Whether the model could answer this request with a tool call: tools
    /// are offered and the round does not forbid calling them.
    pub fn may_call_tools(&self) -> bool {
        !self.tools().is_empty() && self.tool_choice() != Some(ToolChoice::None)
    }
}

impl ToolChoice {
    /// The OpenAI wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Required => "required",
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl CompletionRequest {
    /// The last user message: the prompt a scripted test double answers.
    pub fn user_text(&self) -> &str {
        self.input()
            .iter()
            .rev()
            .find_map(|item| match item {
                CompletionInput::Message { role, content } if role == "user" => {
                    Some(content.as_str())
                }
                CompletionInput::Multimodal { role, parts } if role == "user" => {
                    parts.iter().rev().find_map(|part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        ContentPart::Image(_) => None,
                    })
                }
                _ => None,
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompletionResponse {
    pub text: String,
    /// Provider-supplied displayable reasoning, when available. This is a
    /// summary for providers such as OpenAI and explicit thinking text for
    /// local models that return it as part of their response.
    #[serde(default)]
    pub reasoning: Option<String>,
    pub tool_calls: Vec<CompletionInput>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub finish_reason: String,
    /// This response as input: appended to the next request, these items
    /// replay the model's turn in the provider's own shape — its text, its
    /// tool calls and any signed or opaque reasoning state — so a tool loop
    /// continues a conversation without knowing which provider it talks to.
    #[serde(default)]
    pub replay: Vec<CompletionInput>,
    /// The first generated token's top alternatives as `(token, logprob)`,
    /// most likely first. Present only when the request asked for them and the
    /// provider reports them.
    #[serde(default)]
    pub first_token_logprobs: Option<Vec<(String, f32)>>,
    /// What the backend reported this request cost it in time, when it
    /// reports that. `None` otherwise: nothing here is guessed.
    #[serde(default)]
    pub timing: Option<ServedTiming>,
}

/// How a reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Complete,
    CutOff,
    Declined,
    Filtered,
}

/// Fragments of a finish reason that mean the reply stopped at its output limit.
const CUT_OFF_MARKERS: [&str; 4] = ["length", "max_tokens", "max_output_tokens", "incomplete"];

impl Finish {
    /// What a provider's finish reason says, compared without case.
    pub fn of(reason: &str) -> Self {
        let reason = reason.to_ascii_lowercase();
        if CUT_OFF_MARKERS.iter().any(|marker| reason.contains(marker)) {
            Self::CutOff
        } else if reason.contains("content_filter") {
            Self::Filtered
        } else if reason == "refusal" {
            Self::Declined
        } else {
            Self::Complete
        }
    }
}

impl CompletionResponse {
    pub fn finish(&self) -> Finish {
        Finish::of(&self.finish_reason)
    }

    /// An answer that stopped on its own, replayed as one assistant message.
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            replay: vec![CompletionInput::Message {
                role: "assistant".into(),
                content: text.clone(),
            }],
            text,
            finish_reason: "stop".into(),
            ..Default::default()
        }
    }
}

/// How many alternatives to request for the first token. Enough to hold every
/// spelling of a one-word label a tokenizer might start it with.
pub const FIRST_TOKEN_TOP_LOGPROBS: u8 = 10;

/// Read the first token's alternatives from an OpenAI-shaped `logprobs` object
/// (`{"content":[{"token","logprob","top_logprobs":[{"token","logprob"}]}]}`),
/// as llama-server returns it on a choice or on a stream chunk's choice.
pub fn first_token_logprobs(logprobs: &serde_json::Value) -> Option<Vec<(String, f32)>> {
    let first = logprobs.get("content")?.as_array()?.first()?;
    let entry = |value: &serde_json::Value| -> Option<(String, f32)> {
        let token = value.get("token")?.as_str()?.to_string();
        let logprob = value.get("logprob")?.as_f64()? as f32;
        logprob.is_finite().then_some((token, logprob))
    };
    let mut alternatives: Vec<(String, f32)> = first
        .get("top_logprobs")
        .and_then(serde_json::Value::as_array)
        .map(|top| top.iter().filter_map(entry).collect())
        .unwrap_or_default();
    if alternatives.is_empty() {
        alternatives.push(entry(first)?);
    }
    alternatives.sort_by(|a, b| b.1.total_cmp(&a.1));
    Some(alternatives)
}

/// The work a model is asked for. A role is not part of a loaded model's
/// identity: two roles that resolve to the same model share one instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Chat,
    Utility,
    Router,
    Learning,
    Maintenance,
    /// The final grounded audit of a lesson's claims before it publishes
    /// (lesson claim review §14). The one role that may name a cloud model.
    Verifier,
}

/// Why a turn or job runs on the model it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelOrigin {
    /// The chat model set in Settings.
    Default,
    /// The chat's own choice.
    ChatOverride,
    /// This request only; nothing is persisted.
    RequestOverride,
    /// The Learning model set in Settings.
    LearningRole,
    /// The Verifier model set in Settings.
    VerifierRole,
}

/// Whether the work needs the model to call tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolSupport {
    Required,
    #[default]
    NotNeeded,
}

/// What the work needs from the model it is given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelRequirements {
    /// The smallest window this work can run in, measured (never a constant). `None` = any.
    pub min_context_tokens: Option<usize>,
    pub tools: ToolSupport,
}

/// A model and the reason it was chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedModel {
    pub model: ModelRef,
    pub origin: ModelOrigin,
}

/// Why loaded models stop being handed out. Whoever holds one keeps it until
/// their work ends; the next request loads afresh.
#[derive(Clone, Debug)]
pub enum InvalidationCause {
    /// A downloaded model's row was deleted.
    ModelDeleted { model_id: String },
    /// LLM settings were written. Either side is `None` when it could not be
    /// read, which leaves nothing to compare: every loaded model is stale.
    SettingsChanged {
        previous: Option<Box<LLMSettingsDto>>,
        current: Option<Box<LLMSettingsDto>>,
    },
    /// A cloud provider's API key was saved.
    CredentialsChanged { provider: CloudProvider },
    /// A remote server's authentication header value was saved or cleared.
    /// The value lives in the keyring, so no settings comparison sees it.
    RemoteAuthChanged { server: RemoteServer },
}

/// A model server the user runs and connects to over the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteServer {
    Ollama,
    LlamaCpp,
}

/// The authentication header a remote model server expects on every request.
/// The value is a credential: it is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteHeader {
    pub name: String,
    pub value: String,
}

impl std::fmt::Debug for RemoteHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteHeader")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// A loaded model held for one turn or job. The holder keeps `llm` until the
/// work ends, whatever is chosen in the meantime.
pub struct PinnedModel {
    pub llm: std::sync::Arc<dyn LLMPort>,
    pub resolved: ResolvedModel,
    /// The loaded instance serving `llm`, shared by every holder of it.
    pub instance_id: u64,
    /// Why the instance runs degraded (on CPU), when it does.
    pub degraded: Option<String>,
}

#[cfg(test)]
mod tests;
