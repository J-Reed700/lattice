//! Native OpenAI Responses and Anthropic Messages adapters.
//! Explicit selection only; Auto never sends local documents to a cloud provider.
use crate::llm::backend::{read_bounded_json, ModelBackend, Progress, RetrySink, TextSink};
use crate::llm::engine::vision::not_set_up_to_see;
use crate::llm::fitting::{Fitted, OutputLimits, Thinking};
use crate::llm::resend::{retry_after, HttpFailure, Resend, Verdict};
use crate::llm::scheduler::{rejection, InferenceScheduler, SchedulerRegistry};
use async_trait::async_trait;
use lattice_core::application::services::model_contract::shape::Schema;
use lattice_core::application::{
    contracts::settings::LLMSettingsDto,
    ports::llm_port::{CompletionRequest, CompletionResponse, LLMPort},
};
use lattice_core::domain::models::vision::VisionGeometry;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::error::{AppError, Result};
use protocol::{cloud_provider, protocols, CompletionProtocol, ProviderApi};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod catalog;
pub mod limits;
pub(in crate::llm) mod protocol;
mod reply;
mod streaming;
mod timing;

pub struct CloudLlm {
    protocol: &'static dyn CompletionProtocol,
    model: String,
    key: String,
    endpoint: String,
    client: reqwest::Client,
    /// Longest silence tolerated inside a streamed response.
    stall_timeout: Duration,
    /// The most this model can generate in a reply, when someone knows it
    /// (chosen, the role's own, or the provider's report).
    model_ceiling: Option<u32>,
    context_window: usize,
    /// The geometry the model was declared to see with; `None` refuses
    /// pictures.
    vision: Option<VisionGeometry>,
    /// Where the provider's answers go: it decides when the next request may
    /// be sent. A client that has not been scheduled has one of its own.
    scheduler: Arc<InferenceScheduler>,
}

impl CloudLlm {
    /// Behind the provider's shared scheduler, so every role on one provider
    /// queues in one place.
    pub fn schedule(
        mut self,
        schedulers: &crate::llm::scheduler::SchedulerRegistry,
    ) -> std::sync::Arc<dyn LLMPort> {
        let scheduler = schedulers.cloud(self.protocol.name());
        self.scheduler = Arc::clone(&scheduler);
        std::sync::Arc::new(crate::llm::scheduler::ScheduledLlm::new(
            std::sync::Arc::new(self),
            scheduler,
        ))
    }

    /// This client as a port, behind a scheduler of its own.
    pub fn into_port(self) -> std::sync::Arc<dyn LLMPort> {
        self.schedule(&crate::llm::scheduler::SchedulerRegistry::default())
    }

    /// A client for `settings.model`, sending replies of at most
    /// `output_ceiling` tokens. A model whose provider requires a ceiling is
    /// not given one made up.
    pub fn new(
        settings: &LLMSettingsDto,
        key: String,
        output_ceiling: Option<u32>,
    ) -> Result<Self> {
        if key.trim().is_empty() || settings.model.trim().is_empty() {
            return Err(AppError::InvalidConfig(
                "Cloud model and API key are required".into(),
            ));
        }
        let protocols = protocols(cloud_provider(settings.provider)?);
        let protocol = protocols.completion;
        let model_ceiling = limits::ceiling_for(protocols.limits, &settings.model, output_ceiling)?;
        let endpoint = format!("{}{}", protocol.api_base(), protocol.completion_path());
        // No client-wide timeout: a long answer is bounded by the request's time
        // budget, and a streamed one additionally by stall detection.
        let client = lattice_core::shared::http::reqwest_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| AppError::InvalidConfig(WithCauses(&e).to_string()))?;
        Ok(Self {
            protocol,
            model: settings.model.clone(),
            key,
            endpoint,
            client,
            stall_timeout: Duration::from_secs(u64::from(settings.timeout_seconds.max(1))),
            model_ceiling,
            context_window: settings.context_window as usize,
            vision: None,
            scheduler: SchedulerRegistry::default().cloud(protocol.name()),
        })
    }

    /// This client with the geometry its model was declared to see with.
    pub fn with_vision(mut self, vision: Option<VisionGeometry>) -> Self {
        self.vision = vision;
        self
    }

    /// This client sending to `endpoint` instead of the provider's public
    /// API: a gateway that speaks the same format, or a stub server in tests.
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    fn body(&self, fitted: &Fitted<'_>, stream: bool) -> Result<Value> {
        if fitted.request().has_images() && self.vision.is_none() {
            return Err(not_set_up_to_see(&self.model));
        }
        self.protocol.body(&self.model, fitted, stream)
    }

    /// Every attempt and its wait share one `deadline`, so a retry never
    /// multiplies the caller's time budget. A request lost on its way or
    /// refused by a server error is sent again under `resend`'s rule. A
    /// refusal for load is resent when the provider's scheduler reopens
    /// admission: as often as a `retry-after` asks, otherwise three attempts
    /// in all. `bound_body` applies what is left of the budget to the whole
    /// exchange; without it only the wait for response headers is bounded and
    /// the streamed body is left to stall detection.
    /// Returns the response with the instant its attempt went out.
    async fn post(
        &self,
        body: &Value,
        deadline: Option<Instant>,
        bound_body: bool,
        resend: &mut Resend<'_>,
    ) -> Result<(reqwest::Response, Instant)> {
        loop {
            let remaining =
                deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                return Err(resend
                    .take_throttle_error()
                    .unwrap_or_else(|| self.budget_error()));
            }
            let request = self.client.post(&self.endpoint).json(body);
            let request = match remaining.filter(|_| bound_body) {
                Some(remaining) => request.timeout(remaining),
                None => request,
            };
            let request = self.protocol.sign(request, &self.key);
            let sent = Instant::now();
            let send = request.send();
            let response = if let Some(remaining) = remaining.filter(|_| !bound_body) {
                tokio::time::timeout(remaining, send)
                    .await
                    .map_err(|_| self.budget_error())?
            } else {
                send.await
            };
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    let error = self.exchange_failure(error, deadline, "Cloud request failed");
                    resend.after(error, None, false).await?;
                    continue;
                }
            };
            let status = response.status();
            if status.is_success() {
                self.scheduler.accepted();
                return Ok((response, sent));
            }
            // Avoid echoing provider bodies which can contain submitted user text.
            if status == reqwest::StatusCode::BAD_REQUEST {
                let error = status_error(self.protocol, status, &Value::Null);
                let raw_reply = lattice_core::shared::http::read_json_bounded::<Value>(
                    response,
                    lattice_core::shared::http::MAX_ERROR_BODY_BYTES,
                )
                .await
                .unwrap_or(Value::Null);
                let reply = unwrap_error_reply(&raw_reply);
                let kind = reply
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .or_else(|| reply.pointer("/error/code").and_then(Value::as_str))
                    .or_else(|| reply.pointer("/error/status").and_then(Value::as_str))
                    .unwrap_or_default();
                let reason = reply
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let refusal = self.protocol.format_refusal(body, reason);
                if self.protocol.out_of_credit(status, reply) {
                    return Err(credit_balance_error(self.protocol.shown_name()));
                }
                if let Some(refusal) = refusal {
                    return Err(refusal);
                }
                if let Some(typed) = rejection::structured_output_error(
                    kind,
                    reason,
                    self.protocol.shown_name(),
                    Some(status),
                ) {
                    return Err(typed);
                }
                return Err(error);
            }
            let asked = retry_after(response.headers());
            let (verdict, error) = classify_refusal(self.protocol, response).await;
            resend
                .after_classified(verdict, Some(status.as_u16()), "", error, asked, false)
                .await?;
        }
    }

    /// Exhausting the budget is not a stall, and must not be reported as one.
    fn budget_error(&self) -> AppError {
        AppError::ServiceNotAvailable(format!(
            "{} did not respond within the request's time budget",
            self.protocol.name()
        ))
    }

    /// A failed exchange: the outage it is, unless the caller's deadline is
    /// what ended it.
    fn exchange_failure(
        &self,
        error: reqwest::Error,
        deadline: Option<Instant>,
        what: &str,
    ) -> AppError {
        if error.is_timeout() && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            self.budget_error()
        } else {
            AppError::Network(format!("{what}: {}", WithCauses(&error)))
        }
    }

    /// Sends `body`, and once more with what the provider's fallback makes of
    /// it when the provider refuses it in a way the fallback answers.
    async fn send_with_fallback(
        &self,
        body: &Value,
        deadline: Option<Instant>,
        bound_body: bool,
        resend: &mut Resend<'_>,
    ) -> Result<(reqwest::Response, Instant)> {
        match self.post(body, deadline, bound_body, resend).await {
            Err(error) => match self.protocol.resend_after(&error, body) {
                Some(rewritten) => self.post(&rewritten, deadline, bound_body, resend).await,
                None => Err(error),
            },
            sent => sent,
        }
    }
}

impl CloudLlm {
    /// The whole answer at once.
    async fn complete_whole(&self, fitted: &Fitted<'_>) -> Result<CompletionResponse> {
        let budget = fitted.response_budget();
        let deadline = fitted
            .request()
            .wall_clock_budget()
            .map(|budget| Instant::now() + budget);
        let body = self.body(fitted, false)?;
        let mut resend = Resend::new(
            self.protocol.name(),
            deadline.map(tokio::time::Instant::from_std),
            None,
        )
        .with_scheduler(&self.scheduler);
        loop {
            let (response, _) = self
                .send_with_fallback(&body, deadline, true, &mut resend)
                .await?;
            match read_bounded_json(
                response,
                budget.max_whole_bytes,
                || budget.over_whole_bytes("Cloud"),
                |e| self.exchange_failure(e, deadline, "Invalid cloud response"),
                |e| AppError::Network(format!("Invalid cloud response: {e}")),
            )
            .await
            {
                // Without the server's own timings a whole answer at once has no
                // edge between reading and writing, so it is not timed.
                Ok(value) => {
                    let parsed = self.protocol.parse_reply(value)?;
                    budget.check_tool_calls(parsed.tool_calls.len(), "Cloud")?;
                    return Ok(parsed);
                }
                Err(error @ AppError::Network(_)) => {
                    resend.after(error, None, false).await?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// The answer as it is written, text and thinking handed on as they arrive.
    async fn complete_streamed(
        &self,
        fitted: &Fitted<'_>,
        on_text: &TextSink<'_>,
        on_reasoning: Option<&TextSink<'_>>,
        on_retry: Option<&RetrySink<'_>>,
    ) -> Result<CompletionResponse> {
        let budget = fitted.response_budget();
        let request = fitted.request();
        let deadline = request
            .wall_clock_budget()
            .map(|budget| Instant::now() + budget);
        let body = self.body(fitted, true)?;
        let mut resend = Resend::new(
            self.protocol.name(),
            deadline.map(tokio::time::Instant::from_std),
            on_retry,
        )
        .with_scheduler(&self.scheduler);
        request
            .within_time_budget(async {
                loop {
                    let (response, sent) = self
                        .send_with_fallback(&body, deadline, false, &mut resend)
                        .await?;
                    let delivered = AtomicBool::new(false);
                    let text = |piece: String| {
                        delivered.store(true, Ordering::Relaxed);
                        on_text(piece)
                    };
                    let reasoning = |piece: String| match on_reasoning {
                        Some(on_reasoning) => {
                            delivered.store(true, Ordering::Relaxed);
                            on_reasoning(piece)
                        }
                        None => Ok(()),
                    };
                    match streaming::drain(
                        self.protocol,
                        response.bytes_stream(),
                        budget,
                        self.stall_timeout,
                        sent,
                        &text,
                        &reasoning,
                    )
                    .await
                    {
                        Err(error) => {
                            let verdict = match &error {
                                AppError::Network(_) | AppError::RateLimitExceeded(_) => {
                                    Verdict::Resend
                                }
                                AppError::ServiceNotAvailable(_) => Verdict::ResendOnce,
                                _ => return Err(error),
                            };
                            resend
                                .after_classified(
                                    verdict,
                                    None,
                                    "",
                                    error,
                                    None,
                                    delivered.load(Ordering::Relaxed),
                                )
                                .await?
                        }
                        answer => return answer,
                    }
                }
            })
            .await
            .map_err(|_| self.budget_error())?
    }
}

#[async_trait]
impl ModelBackend for CloudLlm {
    fn model_name(&self) -> &str {
        &self.model
    }
    fn provider_name(&self) -> &str {
        self.protocol.name()
    }
    fn window(&self) -> usize {
        self.context_window
    }
    fn thinking(&self, request: &CompletionRequest) -> Thinking {
        self.protocol.thinking(&self.model, request)
    }
    fn supports_interleaved_tool_thinking(&self) -> bool {
        true
    }
    fn output_limits(&self) -> OutputLimits {
        OutputLimits::of(self.model_ceiling)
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
    fn enforces(&self, schema: &Schema) -> bool {
        self.protocol.enforces(schema.as_json())
    }
    fn is_alive(&self) -> bool {
        true
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(!self.key.is_empty())
    }
    async fn send(
        &self,
        fitted: &Fitted<'_>,
        progress: Progress<'_>,
    ) -> Result<CompletionResponse> {
        match progress {
            Progress::None => self.complete_whole(fitted).await,
            Progress::Streamed {
                on_text,
                on_reasoning,
                on_retry,
            } => {
                self.complete_streamed(fitted, on_text, on_reasoning, on_retry)
                    .await
            }
        }
    }
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// Google's OpenAI-compatible and streaming endpoints can wrap an error object
/// in a single-element JSON array (`[{"error": {...}}]`).
fn unwrap_error_reply(reply: &Value) -> &Value {
    reply
        .as_array()
        .and_then(|items| items.first())
        .filter(|first| first.is_object())
        .unwrap_or(reply)
}

fn set_field(value: &mut Value, key: &str, field_value: Value) -> Result<()> {
    value
        .as_object_mut()
        .ok_or_else(|| AppError::InvalidState("Expected a JSON object".into()))?
        .insert(key.into(), field_value);
    Ok(())
}

#[cfg(test)]
mod tests;

/// A 400 from an account out of credit is a setting to fix.
fn credit_balance_error(shown: &str) -> AppError {
    AppError::InvalidConfig(format!(
        "{shown} refused the request because the account's credit balance is too low \
         (HTTP 400): add credits to the account, or choose another model in Settings → Models & AI → Models & Roles"
    ))
}

/// The error for a refused response; only a 429's body is read, as it alone
/// tells an account with nothing left from a busy one. The body is never
/// shown.
async fn refusal(api: &dyn ProviderApi, response: reqwest::Response) -> AppError {
    classify_refusal(api, response).await.1
}

async fn classify_refusal(
    api: &dyn ProviderApi,
    response: reqwest::Response,
) -> (Verdict, AppError) {
    let status = response.status();
    let reply = if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        lattice_core::shared::http::read_json_bounded::<Value>(
            response,
            lattice_core::shared::http::MAX_ERROR_BODY_BYTES,
        )
        .await
        .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    classify_status(api, status, &reply)
}

/// A provider's refusal, typed by what waiting can change: a rejected key or
/// an unknown model is a setting to fix, a rate limit or server error is an
/// outage, and any other refusal would be refused again.
fn status_error(api: &dyn ProviderApi, status: reqwest::StatusCode, reply: &Value) -> AppError {
    classify_status(api, status, reply).1
}

fn classify_status(
    api: &dyn ProviderApi,
    status: reqwest::StatusCode,
    reply: &Value,
) -> (Verdict, AppError) {
    let reply = unwrap_error_reply(reply);
    let (shown, name) = (api.shown_name(), api.name());
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS && api.out_of_credit(status, reply) {
        return (
            Verdict::Fail,
            AppError::InvalidConfig(format!(
                "{shown} says the account has no credit or quota left (HTTP 429): add credit \
                 to the account, or choose another model in Settings → Models & AI → Models & Roles"
            )),
        );
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS && api.spend_limit_reached(status, reply) {
        return (
            Verdict::Fail,
            AppError::InvalidConfig(format!(
                "{shown} refused the request because the provider account reached its monthly \
                 spend limit (HTTP 429): raise the limit on the provider's account page, or \
                 choose another model in Settings → Models & AI → Models & Roles"
            )),
        );
    }
    let description = match status.as_u16() {
        401 => format!(
            "{shown} rejected the saved API key (HTTP {status}): replace it in Settings → Models & AI → Connections"
        ),
        403 => format!(
            "{shown} refused the saved API key access to this model (HTTP {status}): check the \
             key's permissions, or choose another model in Settings → Models & AI → Models & Roles"
        ),
        404 => format!(
            "{shown} does not offer the configured model (HTTP {status}): choose another in \
             Settings → Models & AI → Models & Roles"
        ),
        402 => format!(
            "{shown} needs the account's billing or payment details fixed (HTTP {status}): fix \
             them on the provider's account page, or choose another model in Settings → Models & AI → Models & Roles"
        ),
        408 | 429 | 500..=599 => format!("{name} API returned HTTP {status}"),
        _ => format!("{shown} rejected this request (HTTP {status})."),
    };
    HttpFailure::classify(Some(status.as_u16()), "", description)
}

#[cfg(test)]
mod resend_tests;

#[cfg(test)]
mod transport_tests;
