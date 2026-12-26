//! The one contract of a model call: its identity and the single place it is
//! attached to the request. [`ask`] sends a contract and holds the single rule
//! for a reply that cannot be used.

use self::shape::Schema;
use crate::application::ports::llm_port::{
    BackendTelemetry, CacheHold, CompletionPort, CompletionRequest, CompletionResponse, LLMPort,
    ModelCapabilities, Pace, PromptCacheControl, RequestLoad, TokenCounting,
};
use crate::domain::models::vision::VisionGeometry;
use crate::shared::error::{AppError, Result};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod ask;
pub mod conversation;
pub mod edit;
mod json_diag;
pub mod kept;
pub mod legacy;
pub mod packed;
pub mod reply;
pub mod request;
pub mod shape;
pub mod shown;
pub mod tools;
pub mod units;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ContractId(&'static str);

impl ContractId {
    pub const fn new(id: &'static str) -> Self {
        Self(id)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

/// A model call's identity and the typed input its prompt is built from.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractCall {
    pub id: ContractId,
    pub input: serde_json::Value,
}

pub trait Contract {
    const ID: ContractId;
    type Input: Serialize + DeserializeOwned;
}

/// The input of a contract whose prompt is built only from text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptInput {
    pub system: String,
    pub prompt: String,
}

impl ContractCall {
    pub fn of<C: Contract>(input: &C::Input) -> Result<Self> {
        let input = serde_json::to_value(input).map_err(|error| {
            AppError::InternalError(format!(
                "The input of the {} call could not be recorded: {error}",
                C::ID.as_str()
            ))
        })?;
        Ok(Self { id: C::ID, input })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn input_as<C: Contract>(&self) -> Option<C::Input> {
        (self.id == C::ID)
            .then(|| serde_json::from_value(self.input.clone()).ok())
            .flatten()
    }
}

struct Tagged<'a> {
    llm: &'a dyn LLMPort,
    call: &'a ContractCall,
}

/// `llm` with `call` attached to every request sent through it.
pub fn tagged<'a>(llm: &'a dyn LLMPort, call: &'a ContractCall) -> impl LLMPort + 'a {
    Tagged { llm, call }
}

impl Tagged<'_> {
    fn attach(&self, request: &CompletionRequest) -> CompletionRequest {
        request.of_contract(self.call)
    }
}

#[async_trait]
impl CompletionPort for Tagged<'_> {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.llm.complete(&self.attach(request)).await
    }

    async fn complete_with_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        self.llm
            .complete_with_progress(&self.attach(request), on_text)
            .await
    }

    async fn complete_with_retry_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        self.llm
            .complete_with_retry_progress(&self.attach(request), on_text, on_retry)
            .await
    }

    async fn complete_with_reasoning_progress(
        &self,
        request: &CompletionRequest,
        on_text: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_reasoning: &(dyn Fn(String) -> Result<()> + Send + Sync),
        on_retry: &(dyn Fn(usize) -> Result<()> + Send + Sync),
    ) -> Result<CompletionResponse> {
        self.llm
            .complete_with_reasoning_progress(
                &self.attach(request),
                on_text,
                on_reasoning,
                on_retry,
            )
            .await
    }

    async fn is_ready(&self) -> Result<bool> {
        self.llm.is_ready().await
    }
}

impl ModelCapabilities for Tagged<'_> {
    fn model_name(&self) -> &str {
        self.llm.model_name()
    }

    fn max_context_tokens(&self) -> usize {
        self.llm.max_context_tokens()
    }

    fn supports_tool_calling(&self) -> bool {
        self.llm.supports_tool_calling()
    }

    fn enforces(&self, schema: &Schema) -> bool {
        self.llm.enforces(schema)
    }

    fn vision(&self) -> Option<VisionGeometry> {
        self.llm.vision()
    }

    fn thinks_before_answering(&self) -> bool {
        self.llm.thinks_before_answering()
    }

    fn supports_native_thinking(&self) -> bool {
        self.llm.supports_native_thinking()
    }

    fn supports_interleaved_tool_thinking(&self) -> bool {
        self.llm.supports_interleaved_tool_thinking()
    }

    fn provider_name(&self) -> &str {
        self.llm.provider_name()
    }
}

#[async_trait]
impl TokenCounting for Tagged<'_> {
    fn chars_per_token(&self) -> f64 {
        self.llm.chars_per_token()
    }

    fn count_tokens(&self, text: &str) -> usize {
        self.llm.count_tokens(text)
    }

    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        self.llm.count_tokens_exact(text).await
    }

    fn counts_tokens_exactly(&self) -> bool {
        self.llm.counts_tokens_exactly()
    }
}

impl BackendTelemetry for Tagged<'_> {
    fn is_alive(&self) -> bool {
        self.llm.is_alive()
    }

    fn pace(&self) -> Option<Pace> {
        self.llm.pace()
    }

    fn requests(&self) -> Option<RequestLoad> {
        self.llm.requests()
    }
}

impl PromptCacheControl for Tagged<'_> {
    fn hold_cache(&self, key: &str) -> Option<CacheHold> {
        self.llm.hold_cache(key)
    }

    fn keeps_read_prompts(&self) -> bool {
        self.llm.keeps_read_prompts()
    }
}

/// An error's own text, without its variant's prefix.
pub fn refusal(error: &AppError) -> String {
    match error {
        AppError::InvalidInput(reason)
        | AppError::InvalidData(reason)
        | AppError::ValidationFailed(reason)
        | AppError::ModelAnswerUnusable(reason)
        | AppError::AnswerCutOff(reason)
        | AppError::Json {
            message: reason, ..
        } => reason.clone(),
        other => other.to_string(),
    }
}
