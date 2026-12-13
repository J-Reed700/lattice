//! Ollama over its native `/api/chat`: messages, streamed answers, tool calls
//! and thinking, behind one typed completion.
//!
//! # Timeout policy
//!
//! Every bound is per request; the shared client deliberately has none.
//! `ClientBuilder::timeout` is a *total* deadline that includes the response
//! body, so a client-wide value silently truncates any generation that takes
//! longer than it — exactly what a long answer does. Probes pass `.timeout(..)`
//! themselves; a completion bounds the wait for response headers and the
//! silence between chunks with `stream_timeout`, and the whole exchange with
//! the request's time budget. Do not reintroduce a client-wide timeout.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use reqwest::{Client, StatusCode};
use tracing::{debug, warn};

use crate::features::llm::backend::{ignore_retry, ignore_text, ModelBackend, Progress, RetrySink};
use crate::features::llm::engine::circuit_breaker::{
    CircuitBreaker, CircuitBreakerConfig, CircuitBreakerError,
};
use crate::features::llm::engine::types::{
    OllamaChatMessage, OllamaChatRequest, OllamaChatStreamResponse, OllamaTool, OllamaToolCall,
    OllamaToolCallFunction,
};
use crate::features::llm::engine::vision::{not_set_up_to_see, user_parts};
use crate::features::llm::engine::GenerationConfig;
use crate::features::llm::fitting::{Fitted, OutputLimits, ResponseBudget, StreamBudget, Thinking};
use crate::features::llm::resend::{retry_after, HttpFailure, Resend, Verdict};
use crate::features::llm::scheduler::{rejection, ScheduledLlm, SchedulerRegistry};
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse, ContentPart, RemoteHeader,
    ServedTiming, ThinkingMode,
};
use lattice_core::application::ports::LLMPort;
use lattice_core::domain::models::vision::VisionGeometry;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::http::{auth_header_map, reqwest_client_builder};

const DEFAULT_OLLAMA_MAX_CONCURRENCY: usize = 3;

/// Requests in flight to Ollama at once; its scheduler admits no more.
/// Configured via `LATTICE_OLLAMA_MAX_CONCURRENCY` (legacy alias: `RECALL_OLLAMA_MAX_CONCURRENCY`).
pub(crate) fn ollama_max_concurrency() -> usize {
    std::env::var("LATTICE_OLLAMA_MAX_CONCURRENCY")
        .or_else(|_| std::env::var("RECALL_OLLAMA_MAX_CONCURRENCY"))
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_OLLAMA_MAX_CONCURRENCY)
}

/// Async HTTP client for one model on one Ollama server.
pub struct OllamaClient {
    base_url: String,
    model_name: String,
    client: Client,
    /// Bound on probes such as the health check.
    timeout: Duration,
    /// Longest wait for response headers, and for each chunk once streaming.
    stream_timeout: Duration,
    config: GenerationConfig,
    circuit_breaker: CircuitBreaker,
    /// The geometry the model was declared to see with; `None` refuses
    /// pictures.
    vision: Option<VisionGeometry>,
    /// The window every request asks for as `num_ctx`, and the one prompts
    /// are sized against. Ollama otherwise runs at its own server default,
    /// often 4,096 tokens, and silently drops the front of a longer prompt.
    context_window: usize,
}

/// The window assumed when neither the settings nor the server say: the
/// settings' own default.
const FALLBACK_CONTEXT_WINDOW: usize = 131_072;

impl OllamaClient {
    /// The mode the model runs `request` in: the user's pin, or the request
    /// with tool rounds held off (and every Qwen 3.5 size guarded per `track-a.md`).
    fn thinking_mode(&self, request: &CompletionRequest) -> ThinkingMode {
        self.config
            .thinking_override
            .mode_for_model(&self.model_name, request)
    }

    /// Behind the scheduler of this server's endpoint on `schedulers`.
    pub(crate) fn schedule(self, schedulers: &SchedulerRegistry) -> Arc<dyn LLMPort> {
        let scheduler = schedulers.ollama(&self.base_url, ollama_max_concurrency());
        Arc::new(ScheduledLlm::new(Arc::new(self), scheduler))
    }

    /// This client as a port, behind a scheduler of its own.
    pub fn into_port(self) -> Arc<dyn LLMPort> {
        self.schedule(&SchedulerRegistry::default())
    }

    /// A client for `model_name` with the default probe and stream timeouts.
    pub fn with_model(base_url: impl Into<String>, model_name: impl Into<String>) -> Result<Self> {
        Self::with_model_and_timeouts(
            base_url,
            model_name,
            Duration::from_secs(120),
            Duration::from_secs(300),
        )
    }

    /// `timeout` bounds probes; `stream_timeout` bounds the wait for headers
    /// and the silence between chunks of an answer.
    pub fn with_model_and_timeouts(
        base_url: impl Into<String>,
        model_name: impl Into<String>,
        timeout: Duration,
        stream_timeout: Duration,
    ) -> Result<Self> {
        Self::with_model_and_timeouts_and_header(
            base_url,
            model_name,
            timeout,
            stream_timeout,
            None,
        )
    }

    /// As [`Self::with_model_and_timeouts`], with an optional header sent on
    /// every request.
    pub fn with_model_and_timeouts_and_header(
        base_url: impl Into<String>,
        model_name: impl Into<String>,
        timeout: Duration,
        stream_timeout: Duration,
        auth_header: Option<RemoteHeader>,
    ) -> Result<Self> {
        // Do not follow HTTP redirects on clients carrying auth headers:
        // redirects can leak credentials cross-origin or downgrade POST to GET.
        let mut builder = reqwest_client_builder().redirect(reqwest::redirect::Policy::none());
        if let Some(RemoteHeader { name, value }) = auth_header {
            builder = builder.default_headers(auth_header_map(&name, &value)?);
        }

        let client = builder.build().map_err(|e| {
            AppError::Network(format!("Failed to create HTTP client: {}", WithCauses(&e)))
        })?;

        let model_name = model_name.into();
        if model_name.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Model name cannot be empty".to_string(),
            ));
        }

        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            model_name,
            client,
            timeout,
            stream_timeout,
            config: GenerationConfig::default(),
            circuit_breaker: CircuitBreaker::new(CircuitBreakerConfig::default()),
            vision: None,
            context_window: FALLBACK_CONTEXT_WINDOW,
        })
    }

    /// The window requests ask for and prompts are sized against.
    pub fn with_context_window(mut self, window: usize) -> Self {
        self.context_window = window;
        self
    }

    /// The window to run this model at: the configured one, held to what the
    /// model was trained for and to a `num_ctx` its Modelfile pins, as
    /// `/api/show` reports them. A window past the trained length is
    /// rope-stretched nonsense, and a pinned one is the owner's choice. When
    /// the server cannot say, the configured window stands.
    pub async fn resolve_context_window(&self, configured: Option<usize>) -> usize {
        let limits = self.show_limits().await;
        [configured, limits.trained, limits.pinned]
            .into_iter()
            .flatten()
            .filter(|window| *window > 0)
            .min()
            .unwrap_or(FALLBACK_CONTEXT_WINDOW)
    }

    /// The largest window this model runs at, as `/api/show` reports it.
    pub async fn reported_window(&self) -> Option<usize> {
        let limits = self.show_limits().await;
        [limits.trained, limits.pinned]
            .into_iter()
            .flatten()
            .filter(|window| *window > 0)
            .min()
    }

    /// What `/api/show` says about the model's window; nothing on any failure,
    /// since this only narrows a window that is already known.
    async fn show_limits(&self) -> ShowLimits {
        let url = format!("{}/api/show", self.base_url);
        let response = self
            .client
            .post(&url)
            .json(&serde_json::json!({ "model": self.model_name }))
            .timeout(self.timeout)
            .send()
            .await;
        let Ok(response) = response.and_then(reqwest::Response::error_for_status) else {
            return ShowLimits::default();
        };
        match response.json::<serde_json::Value>().await {
            Ok(show) => ShowLimits::from_show(&show),
            Err(_) => ShowLimits::default(),
        }
    }

    /// The sampling defaults and output ceiling every request starts from.
    pub fn with_generation_config(mut self, config: GenerationConfig) -> Self {
        self.config = config;
        self
    }

    /// The geometry the model was declared to see with.
    pub fn with_vision(mut self, vision: Option<VisionGeometry>) -> Self {
        self.vision = vision;
        self
    }

    /// Whether an Ollama server answers at this URL.
    ///
    /// Probes `/api/tags`, an Ollama-only route, rather than the bare base
    /// URL: a llama.cpp server answers the base URL with its web UI and would
    /// otherwise pass as Ollama, only to 404 on the first generation call.
    pub async fn health_check(&self) -> bool {
        self.reach().await.is_ok()
    }

    /// [`Self::health_check`] with the reason it failed: a server that cannot
    /// be connected to, refused or unreachable, is [`AppError::Network`], an
    /// outage; one that answers without the Ollama API is not.
    pub async fn reach(&self) -> Result<()> {
        let url = format!("{}/api/tags", self.base_url);
        debug!("Performing Ollama health check at {}", url);
        let response = self
            .client
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|error| {
                warn!(error = %WithCauses(&error), "Ollama health check failed");
                network_error(error)
            })?;
        let status = response.status();
        if status == StatusCode::OK {
            return Ok(());
        }
        warn!(%status, "Ollama health check failed");
        Err(AppError::ServiceNotAvailable(format!(
            "the server answered the Ollama model list with HTTP {status}"
        )))
    }

    /// The `/api/chat` body for a fitted request.
    fn chat_request(&self, fitted: &Fitted<'_>) -> Result<OllamaChatRequest> {
        let request = fitted.request();
        if request.has_images() && self.vision.is_none() {
            return Err(not_set_up_to_see(&self.model_name));
        }
        let mut messages: Vec<OllamaChatMessage> = Vec::with_capacity(request.input().len());
        // Ollama names the tool a result answers rather than the call's id,
        // so each id is resolved to the name of the call it answers.
        let mut call_names = HashMap::new();
        for input in request.input() {
            let message = match input {
                CompletionInput::Message { role, content } => OllamaChatMessage {
                    role: role.clone(),
                    content: content.clone(),
                    thinking: None,
                    images: None,
                    tool_calls: None,
                    tool_name: None,
                },
                // Ollama takes a message's pictures as a list of base64
                // strings beside its text.
                CompletionInput::Multimodal { role, parts } => {
                    let text: Vec<&str> = user_parts(role, parts, |part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        ContentPart::Image(_) => None,
                    })?
                    .into_iter()
                    .flatten()
                    .collect();
                    OllamaChatMessage {
                        role: role.clone(),
                        content: text.join("\n"),
                        thinking: None,
                        images: Some(
                            input
                                .images()
                                .map(|image| image.data_base64.clone())
                                .collect(),
                        ),
                        tool_calls: None,
                        tool_name: None,
                    }
                }
                CompletionInput::Native { value } => {
                    let message = serde_json::from_value::<OllamaChatMessage>(value.clone())
                        .map_err(|_| {
                            AppError::InvalidInput(
                                "Ollama cannot replay provider-native history from another provider"
                                    .into(),
                            )
                        })?;
                    for (index, call) in message.tool_calls.iter().flatten().enumerate() {
                        call_names.insert(call_id(index), call.function.name.clone());
                    }
                    message
                }
                CompletionInput::ToolCall {
                    id,
                    name,
                    arguments,
                } => {
                    call_names.insert(id.clone(), name.clone());
                    let call = OllamaToolCall {
                        call_type: "function".into(),
                        function: OllamaToolCallFunction {
                            name: name.clone(),
                            arguments: arguments.clone(),
                            index: None,
                        },
                    };
                    if let Some(last) = messages
                        .last_mut()
                        .filter(|message| message.role == "assistant")
                    {
                        last.tool_calls.get_or_insert_with(Vec::new).push(call);
                        continue;
                    }
                    OllamaChatMessage {
                        role: "assistant".into(),
                        content: String::new(),
                        thinking: None,
                        images: None,
                        tool_calls: Some(vec![call]),
                        tool_name: None,
                    }
                }
                CompletionInput::ToolResult { id, output } => {
                    let tool_name = call_names.get(id).cloned().ok_or_else(|| {
                        AppError::InvalidInput(
                            "Ollama tool result has no matching preceding tool call".into(),
                        )
                    })?;
                    OllamaChatMessage {
                        role: "tool".into(),
                        content: output.clone(),
                        thinking: None,
                        images: None,
                        tool_calls: None,
                        tool_name: Some(tool_name),
                    }
                }
            };
            messages.push(message);
        }
        let tools = (!request.tools().is_empty()).then(|| {
            request
                .tools()
                .iter()
                .map(|tool| OllamaTool::new(&tool.name, &tool.description, tool.parameters.clone()))
                .collect()
        });
        let sampling = fitted.effective_sampling().unwrap_or_default();
        // Thinking is a template switch on Ollama as on llama.cpp, decided the
        // same way: the user's pin, or the request with tool rounds held off.
        let thinks = fitted.thinking().is_on();
        let profile = self.config.profile(thinks);
        let mut options = HashMap::from([
            (
                "temperature".to_string(),
                serde_json::json!(sampling.temperature.unwrap_or(profile.temperature)),
            ),
            (
                "top_p".to_string(),
                serde_json::json!(sampling.top_p.unwrap_or(profile.top_p)),
            ),
            (
                "top_k".to_string(),
                serde_json::json!(sampling.top_k.unwrap_or(profile.top_k)),
            ),
            (
                "presence_penalty".to_string(),
                serde_json::json!(sampling
                    .presence_penalty
                    .unwrap_or(profile.presence_penalty)),
            ),
            (
                "repeat_penalty".to_string(),
                serde_json::json!(profile.repeat_penalty),
            ),
            (
                "num_ctx".to_string(),
                serde_json::json!(self.context_window),
            ),
        ]);
        if let Some(num_predict) = fitted.ceiling() {
            options.insert("num_predict".to_string(), serde_json::json!(num_predict));
        }
        if !request.stop().is_empty() {
            options.insert("stop".to_string(), serde_json::json!(request.stop()));
        }

        // `think: false` is sent every time thinking is off: Ollama rejects
        // only a truthy `think` on a model without thinking, and leaving it out
        // let Qwen 3.5 think by its template's default. Turned on, a level
        // goes through only when the request itself asked to think (so cloud
        // `reasoning_effort` levels like `"low"` do not leak when thinking is
        // pinned on), and `true` otherwise.
        let effort = request
            .reasoning_effort
            .as_deref()
            .filter(|_| request.thinking == ThinkingMode::On);
        let think = match (thinks, effort) {
            (false, _) => serde_json::Value::Bool(false),
            (true, None | Some("none")) => serde_json::Value::Bool(true),
            (true, Some(effort @ ("low" | "medium" | "high"))) => {
                serde_json::Value::String(effort.to_string())
            }
            (true, Some(_)) => {
                return Err(AppError::InvalidInput(
                    "Ollama supports thinking on or off, or low, medium, and high levels".into(),
                ));
            }
        };
        // Ollama's chat API has no `tool_choice`; a round that forbids calls
        // still offers the tools, and the tool loop ignores any call made in it.

        Ok(OllamaChatRequest {
            model: self.model_name.clone(),
            messages,
            stream: true,
            options: Some(options),
            keep_alive: None,
            tools,
            format: request.schema().map(|schema| schema.as_json().clone()),
            think: Some(think),
        })
    }

    /// Stream one chat completion, handing answer text and thinking to the
    /// callbacks as they arrive.
    async fn chat(
        &self,
        fitted: &Fitted<'_>,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: Option<&RetrySink<'_>>,
    ) -> Result<CompletionResponse> {
        let request = fitted.request();
        let body = self.chat_request(fitted)?;
        let budget = fitted.response_budget();
        let deadline = request
            .wall_clock_budget()
            .map(|budget| tokio::time::Instant::now() + budget);
        let mut resend = Resend::new("ollama", deadline, on_retry);
        let exchange = async {
            loop {
                enum AttemptFailure {
                    Classified {
                        verdict: Verdict,
                        status: Option<u16>,
                        kind: String,
                        error: AppError,
                        asked: Option<Duration>,
                    },
                    Raw(AppError),
                }

                let response = self
                    .circuit_breaker
                    .call(async {
                        let send = self
                            .client
                            .post(format!("{}/api/chat", self.base_url))
                            .json(&body)
                            .send();
                        let response = tokio::time::timeout(self.stream_timeout, send)
                            .await
                            .map_err(|_| AttemptFailure::Raw(self.silent()))?
                            .map_err(|err| {
                                let error = network_error(err);
                                let verdict = if matches!(error, AppError::Network(_)) {
                                    Verdict::Resend
                                } else {
                                    Verdict::Fail
                                };
                                AttemptFailure::Classified {
                                    verdict,
                                    status: None,
                                    kind: String::new(),
                                    error,
                                    asked: None,
                                }
                            })?;
                        if response.status().is_success() {
                            Ok(response)
                        } else {
                            let status = response.status();
                            let asked = retry_after(response.headers());
                            let (verdict, error) = classify_status(status);
                            Err(AttemptFailure::Classified {
                                verdict,
                                status: Some(status.as_u16()),
                                kind: String::new(),
                                error,
                                asked,
                            })
                        }
                    })
                    .await;
                let response = match response {
                    Ok(response) => response,
                    Err(CircuitBreakerError::Open) => {
                        return Err(AppError::ServiceNotAvailable(
                            "Ollama API unavailable (circuit breaker open)".into(),
                        ));
                    }
                    Err(CircuitBreakerError::CallFailed(AttemptFailure::Raw(error))) => {
                        return Err(error);
                    }
                    Err(CircuitBreakerError::CallFailed(AttemptFailure::Classified {
                        verdict,
                        status,
                        kind,
                        error,
                        asked,
                    })) => {
                        resend
                            .after_classified(verdict, status, &kind, error, asked, false)
                            .await?;
                        continue;
                    }
                };

                let delivered = AtomicBool::new(false);
                let tracked_text = |piece: String| {
                    delivered.store(true, Ordering::Relaxed);
                    on_text(piece)
                };
                let tracked_reasoning = |piece: String| {
                    delivered.store(true, Ordering::Relaxed);
                    on_reasoning(piece)
                };
                let outcome = self
                    .read_stream(response, budget, &tracked_text, &tracked_reasoning)
                    .await;
                match outcome {
                    Ok(response) => return Ok(response),
                    Err((verdict, status, kind, error)) => {
                        resend
                            .after_classified(
                                verdict,
                                status,
                                &kind,
                                error,
                                None,
                                delivered.load(Ordering::Relaxed),
                            )
                            .await?;
                    }
                }
            }
        };
        request.within_time_budget(exchange).await.map_err(|_| {
            AppError::ServiceNotAvailable("Ollama typed completion exceeded its time budget".into())
        })?
    }

    async fn read_stream(
        &self,
        response: reqwest::Response,
        budget: ResponseBudget,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> std::result::Result<CompletionResponse, (Verdict, Option<u16>, String, AppError)> {
        let mut bytes = response.bytes_stream();
        let mut answer = Answer::with_budget(budget);
        while !answer.done {
            let next = tokio::time::timeout(self.stream_timeout, bytes.next())
                .await
                .map_err(|_| (Verdict::Fail, None, String::new(), self.silent()))?;
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|err| {
                let error = network_error(err);
                let verdict = if matches!(error, AppError::Network(_)) {
                    Verdict::Resend
                } else {
                    Verdict::Fail
                };
                (verdict, None, String::new(), error)
            })?;
            answer
                .budget
                .push_bytes(&chunk)
                .map_err(|error| (Verdict::Fail, None, String::new(), error))?;
            // Lines are split at the byte level, so a character divided
            // between two network chunks is decoded whole.
            while let Some(line) = answer
                .budget
                .next_line()
                .map_err(|error| (Verdict::Fail, None, String::new(), error))?
            {
                answer
                    .push_line(&line, on_text, on_reasoning)
                    .map_err(|error| {
                        let verdict = match &error {
                            AppError::Network(_) | AppError::RateLimitExceeded(_) => {
                                Verdict::Resend
                            }
                            AppError::ServiceNotAvailable(_) => Verdict::ResendOnce,
                            _ => Verdict::Fail,
                        };
                        (verdict, None, String::new(), error)
                    })?;
            }
            answer
                .budget
                .check_pending_event(0)
                .map_err(|error| (Verdict::Fail, None, String::new(), error))?;
        }
        if !answer.done {
            // A last line the server did not terminate.
            let remaining = answer
                .budget
                .take_remainder()
                .map_err(|error| (Verdict::Fail, None, String::new(), error))?;
            answer
                .push_line(&remaining, on_text, on_reasoning)
                .map_err(|error| (Verdict::Fail, None, String::new(), error))?;
        }
        answer.into_response().map_err(|error| {
            let verdict = if matches!(error, AppError::Network(_)) {
                Verdict::Resend
            } else {
                Verdict::Fail
            };
            (verdict, None, String::new(), error)
        })
    }

    fn silent(&self) -> AppError {
        AppError::ServiceNotAvailable(format!(
            "Ollama sent nothing for {}s",
            self.stream_timeout.as_secs()
        ))
    }
}

/// The synthetic id of the `index`-th call in one reply: Ollama gives calls
/// no ids of their own.
fn call_id(index: usize) -> String {
    format!("ollama-call-{index}")
}

/// An HTTP failure as a resend verdict and an error that is safe to show: the
/// status and what it usually means, never the body, which can quote the prompt.
fn classify_status(status: StatusCode) -> (Verdict, AppError) {
    let description = format!("Ollama chat returned HTTP {status}");
    let description = match status.as_u16() {
        404 => format!(
            "{description}: the model is not installed in Ollama (pull it first) or this is not an Ollama server"
        ),
        _ => description,
    };
    HttpFailure::classify(Some(status.as_u16()), "", description)
}

/// The window limits `/api/show` reports for a model.
#[derive(Debug, Default, PartialEq, Eq)]
struct ShowLimits {
    /// `model_info["<architecture>.context_length"]`: what it was trained for.
    trained: Option<usize>,
    /// A `num_ctx` line in the Modelfile's parameters.
    pinned: Option<usize>,
}

impl ShowLimits {
    fn from_show(show: &serde_json::Value) -> Self {
        let trained = show
            .get("model_info")
            .and_then(serde_json::Value::as_object)
            .and_then(|info| {
                info.iter()
                    .find(|(key, _)| key.ends_with(".context_length"))
                    .and_then(|(_, value)| value.as_u64())
            })
            .and_then(|tokens| usize::try_from(tokens).ok());
        let pinned = show
            .get("parameters")
            .and_then(serde_json::Value::as_str)
            .and_then(|parameters| {
                parameters.lines().find_map(|line| {
                    let mut words = line.split_whitespace();
                    (words.next() == Some("num_ctx"))
                        .then(|| words.next()?.parse::<usize>().ok())
                        .flatten()
                })
            });
        Self { trained, pinned }
    }
}

fn network_error(error: reqwest::Error) -> AppError {
    if error.is_connect() {
        AppError::Network("Ollama is not reachable; check that it is running".into())
    } else if error.is_timeout() {
        AppError::ServiceNotAvailable("Ollama request timed out".into())
    } else {
        AppError::Network("Ollama request failed; check the server connection".into())
    }
}

/// One streamed reply as it accumulates.
struct Answer {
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
    fn with_budget(budget: ResponseBudget) -> Self {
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

    fn push_line(
        &mut self,
        line: &[u8],
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> Result<()> {
        let line = line.trim_ascii();
        let line = line.strip_prefix(b"data:").map_or(line, <[u8]>::trim_ascii);
        if line.is_empty() {
            return Ok(());
        }
        let value: serde_json::Value = serde_json::from_slice(line).map_err(|_| {
            AppError::InvalidState("Ollama returned an invalid typed stream chunk".into())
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
                return Err(typed);
            }
            let (_, error) = HttpFailure::classify(
                explicit_status,
                error_kind,
                "Ollama reported an error while generating".into(),
            );
            return Err(error);
        }
        let chunk = serde_json::from_value::<OllamaChatStreamResponse>(value).map_err(|_| {
            AppError::InvalidState("Ollama returned an invalid typed stream chunk".into())
        })?;
        let mut emitted_token = false;
        if !chunk.message.content.is_empty() {
            emitted_token = true;
            self.content.push_str(&chunk.message.content);
            on_text(chunk.message.content)?;
        }
        if let Some(thinking) = chunk.message.thinking.filter(|text| !text.is_empty()) {
            emitted_token = true;
            self.reasoning.push_str(&thinking);
            on_reasoning(thinking)?;
        }
        for call in chunk.message.tool_calls.into_iter().flatten() {
            emitted_token = true;
            let index = call
                .function
                .index
                .unwrap_or_else(|| self.tool_calls.keys().next_back().map_or(0, |k| k + 1));
            if !self.tool_calls.contains_key(&index) {
                self.budget.check_tool_calls(self.tool_calls.len() + 1)?;
            }
            self.tool_calls.insert(index, call);
        }
        if emitted_token {
            self.budget.record_token_event()?;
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

    fn into_response(self) -> Result<CompletionResponse> {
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

#[async_trait]
impl ModelBackend for OllamaClient {
    fn model_name(&self) -> &str {
        &self.model_name
    }

    fn provider_name(&self) -> &str {
        "ollama"
    }

    fn window(&self) -> usize {
        self.context_window
    }

    fn thinking(&self, request: &CompletionRequest) -> Thinking {
        Thinking::from(self.thinking_mode(request))
    }

    fn supports_interleaved_tool_thinking(&self) -> bool {
        matches!(
            self.config.thinking_override,
            lattice_core::application::ports::llm_port::ThinkingPolicy::InterleavedTools
        ) && !lattice_core::application::ports::llm_port::is_qwen35_model(&self.model_name)
    }

    fn output_limits(&self) -> OutputLimits {
        OutputLimits::known(u32::try_from(self.config.max_tokens).unwrap_or(u32::MAX))
    }

    fn supports_tool_calling(&self) -> bool {
        true
    }

    fn vision(&self) -> Option<VisionGeometry> {
        self.vision
    }

    fn keeps_read_prompts(&self) -> bool {
        false
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        true
    }

    fn is_alive(&self) -> bool {
        true
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(self.health_check().await)
    }

    async fn send(
        &self,
        fitted: &Fitted<'_>,
        progress: Progress<'_>,
    ) -> Result<CompletionResponse> {
        match progress {
            Progress::None => {
                self.chat(fitted, &ignore_text, &ignore_text, Some(&ignore_retry))
                    .await
            }
            Progress::Streamed {
                on_text,
                on_reasoning,
                on_retry,
            } => {
                self.chat(
                    fitted,
                    on_text,
                    on_reasoning.unwrap_or(&ignore_text),
                    on_retry,
                )
                .await
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod contract_tests {
    use super::*;
    use lattice_core::application::services::model_contract::legacy;

    #[test]
    fn unindexed_streamed_tool_calls_across_chunks_do_not_overwrite_index_zero() {
        let mut answer = Answer::default();
        let chunk1 = serde_json::json!({
            "model": "qwen",
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    {"function": {"name": "search", "arguments": {"q": "first"}}}
                ]
            },
            "done": false
        });
        let chunk2 = serde_json::json!({
            "model": "qwen",
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    {"function": {"name": "fetch", "arguments": {"id": 2}}}
                ]
            },
            "done": true,
            "done_reason": "stop"
        });
        answer
            .push_line(chunk1.to_string().as_bytes(), &|_| Ok(()), &|_| Ok(()))
            .unwrap();
        answer
            .push_line(chunk2.to_string().as_bytes(), &|_| Ok(()), &|_| Ok(()))
            .unwrap();
        let response = answer.into_response().unwrap();
        assert_eq!(response.tool_calls.len(), 2);
        assert!(matches!(
            &response.tool_calls[0],
            CompletionInput::ToolCall { name, arguments, .. } if name == "search" && arguments["q"] == "first"
        ));
        assert!(matches!(
            &response.tool_calls[1],
            CompletionInput::ToolCall { name, arguments, .. } if name == "fetch" && arguments["id"] == 2
        ));
    }

    #[test]
    fn non_native_tool_calls_coalesce_with_preceding_assistant_message() {
        let client = OllamaClient::with_model("http://localhost:11434", "qwen").unwrap();
        let request = legacy::completion(legacy::Completion {
            input: vec![
                CompletionInput::Message {
                    role: "user".into(),
                    content: "Find both.".into(),
                },
                CompletionInput::Message {
                    role: "assistant".into(),
                    content: "Looking up both.".into(),
                },
                CompletionInput::ToolCall {
                    id: "c1".into(),
                    name: "search".into(),
                    arguments: serde_json::json!({"q": "a"}),
                },
                CompletionInput::ToolCall {
                    id: "c2".into(),
                    name: "fetch".into(),
                    arguments: serde_json::json!({"id": 2}),
                },
                CompletionInput::ToolResult {
                    id: "c1".into(),
                    output: "r1".into(),
                },
                CompletionInput::ToolResult {
                    id: "c2".into(),
                    output: "r2".into(),
                },
            ],
            ..Default::default()
        });
        let wire = client
            .chat_request(&Fitted::uncut(&client, &request))
            .unwrap();
        assert_eq!(wire.messages.len(), 4);
        assert_eq!(wire.messages[1].role, "assistant");
        assert_eq!(wire.messages[1].content, "Looking up both.");
        let calls = wire.messages[1].tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.name, "search");
        assert_eq!(calls[1].function.name, "fetch");
        assert_eq!(wire.messages[2].tool_name.as_deref(), Some("search"));
        assert_eq!(wire.messages[3].tool_name.as_deref(), Some("fetch"));
    }
}
