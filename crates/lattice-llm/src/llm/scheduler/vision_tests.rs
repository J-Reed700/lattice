//! Pictures in the window check: charged by declared geometry in both the
//! estimate and the exact count, never as their base64, and named in a
//! refusal.

use lattice_core::application::ports::{CompletionPort as _, ModelCapabilities as _};

use super::*;
use crate::llama_server::ServerTokenizer;
use crate::llm::backend::{ModelBackend, Progress};
use crate::llm::fitting::{Fitted, OutputLimits, Sent, Thinking};
use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse, ContentPart, ImagePart,
};
use lattice_core::application::services::model_contract::legacy;
use lattice_core::domain::models::vision::{VisionGeometry, VisionPreset};
use lattice_core::shared::error::{AppError, Result};
use parking_lot::Mutex;

/// A model with an 8,192-token window that records what reaches it.
#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Sent>>,
}

#[async_trait]
impl ModelBackend for Recorder {
    fn model_name(&self) -> &str {
        "recorder"
    }
    fn provider_name(&self) -> &str {
        "recorder"
    }
    fn window(&self) -> usize {
        8_192
    }
    fn thinking(&self, _request: &CompletionRequest) -> Thinking {
        Thinking::Off
    }
    fn output_limits(&self) -> OutputLimits {
        OutputLimits::of(None)
    }
    fn supports_tool_calling(&self) -> bool {
        false
    }
    fn vision(&self) -> Option<VisionGeometry> {
        Some(VisionPreset::Qwen25Vl.geometry())
    }
    fn keeps_read_prompts(&self) -> bool {
        false
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
    fn is_alive(&self) -> bool {
        true
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    async fn send(
        &self,
        fitted: &Fitted<'_>,
        _progress: Progress<'_>,
    ) -> Result<CompletionResponse> {
        self.seen.lock().push(fitted.sent());
        Ok(CompletionResponse::from_text("ok"))
    }
}

fn scheduled(model: Arc<Recorder>) -> ScheduledLlm {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    ScheduledLlm::new(model, scheduler)
}

/// `text` from the user with one picture of 400 KB of base64 costing `tokens`.
fn with_picture(text: &str, tokens: u32) -> CompletionRequest {
    legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Multimodal {
            role: "user".into(),
            parts: vec![
                ContentPart::Image(ImagePart {
                    mime: "image/jpeg".into(),
                    data_base64: "A".repeat(400_000),
                    width: 896,
                    height: 1120,
                    tokens,
                    alt: "photo.jpg".into(),
                }),
                ContentPart::Text { text: text.into() },
            ],
        }],
        max_output_tokens: Some(512),
        ..Default::default()
    })
}

#[tokio::test]
async fn a_pictures_bytes_are_never_counted_as_text() {
    let model = Arc::new(Recorder::default());
    let llm = scheduled(model.clone());
    llm.complete(&with_picture("What is this?", 1_282))
        .await
        .unwrap();
    assert_eq!(model.seen.lock().len(), 1);
}

#[tokio::test]
async fn the_estimate_charges_a_pictures_declared_tokens_and_the_refusal_says_so() {
    let model = Arc::new(Recorder::default());
    let llm = scheduled(model.clone());
    let refused = llm
        .complete(&with_picture("What is this?", 8_200))
        .await
        .unwrap_err();
    assert!(
        matches!(refused, AppError::PromptExceedsWindow { .. }),
        "{refused}"
    );
    let told = refused.to_string();
    assert!(
        told.contains(
            "text estimated; 8200 tokens for 1 picture estimated from the model's declared geometry"
        ),
        "{told}"
    );
    assert!(model.seen.lock().is_empty());
}

#[tokio::test]
async fn the_exact_count_adds_the_pictures_to_the_counted_text() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "tokens": vec![1; 3_000] })),
        )
        .mount(&server)
        .await;
    let model = Arc::new(Recorder::default());
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    // 6,000 text tokens by the estimate; the server counts 3,000.
    let text = "x".repeat(24_000);
    llm.complete(&with_picture(&text, 4_000)).await.unwrap();
    let refused = llm.complete(&with_picture(&text, 5_200)).await.unwrap_err();
    let told = refused.to_string();
    assert!(told.contains("prompt is 8224 tokens"), "{told}");
    assert!(told.contains("text counted exactly; 5200 tokens"), "{told}");
    assert_eq!(model.seen.lock().len(), 1);
}

#[test]
fn the_scheduler_reports_its_models_vision() {
    let llm = scheduled(Arc::new(Recorder::default()));
    assert_eq!(llm.vision(), Some(VisionPreset::Qwen25Vl.geometry()));
}
