//! Shared test helpers for `lattice-chat` unit tests and `test-support` consumers.

use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::shared::error::Result;

/// A model that answers every request with the same text.
pub struct MockLLMPort {
    vision: Option<lattice_core::domain::models::vision::VisionGeometry>,
}

impl Default for MockLLMPort {
    fn default() -> Self {
        Self::new()
    }
}

impl MockLLMPort {
    pub fn new() -> Self {
        Self { vision: None }
    }

    /// A mock declared to see with `vision`.
    pub fn with_vision(
        mut self,
        vision: lattice_core::domain::models::vision::VisionGeometry,
    ) -> Self {
        self.vision = Some(vision);
        self
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for MockLLMPort {
    async fn complete(&self, _request: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text("A mock answer.".to_string()))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for MockLLMPort {
    fn model_name(&self) -> &str {
        "mock-llm"
    }

    fn vision(&self) -> Option<lattice_core::domain::models::vision::VisionGeometry> {
        self.vision
    }

    fn max_context_tokens(&self) -> usize {
        4096
    }

    fn provider_name(&self) -> &str {
        "mock"
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for MockLLMPort {}

impl lattice_core::application::ports::BackendTelemetry for MockLLMPort {}

impl lattice_core::application::ports::PromptCacheControl for MockLLMPort {}
