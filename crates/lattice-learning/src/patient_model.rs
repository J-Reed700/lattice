//! A model that waits out a temporary outage instead of failing the work.
//! Outline generation and repair run as one request with progress and a stop
//! button, so a 503 while loading, a rate limit, a dropped connection or a
//! timeout is retried call by call with a backoff growing to five minutes,
//! and every completed call stands. Any other error fails the call.

use std::future::Future;
use std::time::Duration;

use crate::outline_progress::OutlineProgress;
use lattice_core::application::ports::llm_port::{
    BackendTelemetry, CacheHold, CompletionPort, CompletionRequest, CompletionResponse,
    ModelCapabilities, Pace, PromptCacheControl, RequestLoad, TokenCounting,
};
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, ErrorClass, Result};
use lattice_core::shared::runtime::jobs::Backoff;

/// Where a wait is reported, and how it learns that the work was cancelled.
pub trait WaitObserver: Send + Sync {
    /// The next attempt is `seconds` away, after `cause`.
    fn waiting(&self, seconds: u64, cause: &AppError);
    /// An attempt got an answer, so the wait is over.
    fn answered(&self) {}
    fn check_cancelled(&self) -> Result<()>;
}

impl WaitObserver for OutlineProgress {
    fn waiting(&self, seconds: u64, cause: &AppError) {
        self.model_wait(Some(seconds), Some(cause));
        self.detail(format!(
            "Waiting for the model server (retrying in {seconds}s)"
        ));
    }
    fn answered(&self) {
        self.model_wait(None, None);
    }
    fn check_cancelled(&self) -> Result<()> {
        OutlineProgress::check_cancelled(self)
    }
}

/// Maximum number of retries after transient errors before giving up rather
/// than spinning indefinitely.
pub(crate) const MAX_TRANSIENT_RETRIES: usize = 12;

/// Run `attempt` until it succeeds, fails with a non-transient error, or
/// exhausts [`MAX_TRANSIENT_RETRIES`], waiting `backoff` between transient
/// failures. `attempt` receives the number of retries so far.
pub async fn patiently<T, F, Fut>(
    observer: &dyn WaitObserver,
    backoff: Backoff,
    mut attempt: F,
) -> Result<T>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut retries = 0usize;
    loop {
        match attempt(retries).await {
            Err(error)
                if ErrorClass::of(&error).is_temporary() && retries < MAX_TRANSIENT_RETRIES =>
            {
                let delay = backoff.delay(u32::try_from(retries).unwrap_or(u32::MAX));
                tracing::warn!(%error, retries, delay_seconds = delay.as_secs(), "The model server is temporarily unavailable; waiting to retry");
                let until = tokio::time::Instant::now() + delay;
                loop {
                    observer.check_cancelled()?;
                    let left = until.saturating_duration_since(tokio::time::Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    observer.waiting(left.as_secs_f64().ceil() as u64, &error);
                    tokio::time::sleep(left.min(Duration::from_secs(1))).await;
                }
                retries += 1;
            }
            Err(error) if ErrorClass::of(&error).is_temporary() => {
                tracing::warn!(%error, retries, "Stopping retries after reaching transient attempt cap");
                observer.answered();
                return Err(error);
            }
            result => {
                observer.answered();
                return result;
            }
        }
    }
}

/// `inner`, retrying each request through a temporary outage.
pub struct PatientModel<'a> {
    inner: &'a dyn LLMPort,
    observer: &'a dyn WaitObserver,
    backoff: Backoff,
}

impl<'a> PatientModel<'a> {
    pub fn new(inner: &'a dyn LLMPort, observer: &'a dyn WaitObserver) -> Self {
        Self {
            inner,
            observer,
            backoff: Backoff::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_backoff(mut self, backoff: Backoff) -> Self {
        self.backoff = backoff;
        self
    }
}

#[async_trait::async_trait]
impl CompletionPort for PatientModel<'_> {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        patiently(self.observer, self.backoff, |_| {
            self.inner.complete(request)
        })
        .await
    }

    async fn complete_with_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        patiently(self.observer, self.backoff, |_| {
            self.inner.complete_with_progress(request, on_text)
        })
        .await
    }

    async fn complete_with_retry_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        patiently(self.observer, self.backoff, |retries| async move {
            // A retry discards the failed attempt's partial text.
            if retries > 0 {
                on_retry(retries)?;
            }
            self.inner
                .complete_with_retry_progress(request, on_text, on_retry)
                .await
        })
        .await
    }

    async fn complete_with_reasoning_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        patiently(self.observer, self.backoff, |retries| async move {
            if retries > 0 {
                on_retry(retries)?;
            }
            self.inner
                .complete_with_reasoning_progress(request, on_text, on_reasoning, on_retry)
                .await
        })
        .await
    }

    async fn is_ready(&self) -> Result<bool> {
        self.inner.is_ready().await
    }
}

impl ModelCapabilities for PatientModel<'_> {
    fn model_name(&self) -> &str {
        self.inner.model_name()
    }
    fn max_context_tokens(&self) -> usize {
        self.inner.max_context_tokens()
    }
    fn thinks_before_answering(&self) -> bool {
        self.inner.thinks_before_answering()
    }
    fn supports_native_thinking(&self) -> bool {
        self.inner.supports_native_thinking()
    }
    fn supports_interleaved_tool_thinking(&self) -> bool {
        self.inner.supports_interleaved_tool_thinking()
    }
    fn enforces(
        &self,
        schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        self.inner.enforces(schema)
    }
    fn supports_tool_calling(&self) -> bool {
        self.inner.supports_tool_calling()
    }
    fn vision(&self) -> Option<lattice_core::domain::models::vision::VisionGeometry> {
        self.inner.vision()
    }
    fn provider_name(&self) -> &str {
        self.inner.provider_name()
    }
}

#[async_trait::async_trait]
impl TokenCounting for PatientModel<'_> {
    fn chars_per_token(&self) -> f64 {
        self.inner.chars_per_token()
    }
    fn count_tokens(&self, text: &str) -> usize {
        self.inner.count_tokens(text)
    }
    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        patiently(self.observer, self.backoff, |_| {
            self.inner.count_tokens_exact(text)
        })
        .await
    }
    fn counts_tokens_exactly(&self) -> bool {
        self.inner.counts_tokens_exactly()
    }
}

impl BackendTelemetry for PatientModel<'_> {
    fn is_alive(&self) -> bool {
        self.inner.is_alive()
    }
    fn pace(&self) -> Option<Pace> {
        self.inner.pace()
    }
    fn requests(&self) -> Option<RequestLoad> {
        self.inner.requests()
    }
}

impl PromptCacheControl for PatientModel<'_> {
    fn hold_cache(&self, key: &str) -> Option<CacheHold> {
        self.inner.hold_cache(key)
    }
    fn keeps_read_prompts(&self) -> bool {
        self.inner.keeps_read_prompts()
    }
}

#[cfg(test)]
#[path = "patient_model_tests.rs"]
mod tests;
