use super::*;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::application::services::model_contract::legacy;
use std::sync::Mutex;

/// A request held to `schema`, as learning's transport sends one.
fn structured(
    system: &str,
    prompt: String,
    schema: serde_json::Value,
    output_tokens: usize,
) -> GroundedRequest {
    let mut request = legacy::grounded(system, prompt);
    let says = legacy::grounded_says(&mut request);
    *says.output_tokens = output_tokens;
    *says.schema = Some(legacy::schema(schema));
    request.call = answer_options();
    request
}

struct Recorder {
    window: usize,
    sent: Mutex<Vec<CompletionRequest>>,
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Recorder {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(request.clone());
        }
        Ok(CompletionResponse::from_text("{}"))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Recorder {
    fn model_name(&self) -> &str {
        "recorder"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Recorder {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for Recorder {}

impl lattice_core::application::ports::PromptCacheControl for Recorder {}

fn recorder(window: usize) -> Recorder {
    Recorder {
        window,
        sent: Mutex::new(Vec::new()),
    }
}

#[tokio::test]
async fn a_structured_call_sends_the_prompt_whole_with_its_schema() -> Result<()> {
    let llm = recorder(32_000);
    let schema = serde_json::json!({"type": "object"});
    send_tagged(
        &llm,
        structured("Return JSON.", "{\"task\":1}".into(), schema.clone(), 2000),
        None,
        "too large",
    )
    .await?;
    let sent = llm
        .sent
        .lock()
        .map_err(|_| AppError::InternalError("lock".into()))?;
    let request = sent
        .first()
        .ok_or_else(|| AppError::InternalError("unsent".into()))?;
    assert_eq!(request.user_text(), "{\"task\":1}");
    assert_eq!(
        request.schema().map(|schema| schema.as_json()),
        Some(&schema)
    );
    assert_eq!(request.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(request.max_output_tokens(), Some(2000));
    // No learning call is killed by a clock.
    assert!(request.no_time_limit);
    assert_eq!(request.wall_clock_budget(), None);
    Ok(())
}

#[tokio::test]
async fn material_the_window_cannot_hold_names_the_learning_model_and_the_fix() {
    let llm = recorder(4096);
    let error = send_tagged(
        &llm,
        structured(
            "Return JSON.",
            "x".repeat(40_000),
            serde_json::json!({}),
            500,
        ),
        None,
        "The requested learning material does not fit",
    )
    .await
    .err();
    let Some(AppError::WindowTooSmall(message)) = error else {
        panic!("expected a window refusal, got {error:?}");
    };
    assert_eq!(
        message,
        "The requested learning material does not fit in recorder's 4096-token context \
         window. Raise your Learning model's context length in Settings → Models & AI → Models & Roles, or choose \
         a Learning model with a larger window"
    );
    assert!(llm.sent.lock().map(|sent| sent.is_empty()).unwrap_or(false));
}

#[tokio::test]
async fn a_window_error_is_typed_apart_from_a_missing_model() {
    let llm = recorder(4096);
    let error = window_too_small(&llm, "x");
    assert_eq!(ErrorClass::of(&error), ErrorClass::DoesNotFit);
    assert_eq!(
        ErrorClass::of(&AppError::InvalidConfig("no model".into())),
        ErrorClass::Fault
    );
}

/// A backend whose own window check refuses every request with the
/// numbers, as the scheduler and the llama.cpp client do.
struct Refusing;

const NUMBERED_REFUSAL: &str = "This request's prompt is 8500 tokens (counted exactly), \
     which leaves no room for an answer; the configured context window is 8192. It was not sent.";

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Refusing {
    async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
        Err(AppError::PromptExceedsWindow {
            prompt_tokens: 8_500,
            window: 8_192,
            counted_exactly: true,
            message: NUMBERED_REFUSAL.into(),
        })
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Refusing {
    fn model_name(&self) -> &str {
        "refusing"
    }

    fn max_context_tokens(&self) -> usize {
        32_000
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Refusing {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for Refusing {}

impl lattice_core::application::ports::PromptCacheControl for Refusing {}

#[tokio::test]
async fn the_backends_numbered_refusal_reaches_the_learner_once_and_unchanged() {
    let error = send_tagged(
        &Refusing,
        structured("Return JSON.", "{}".into(), serde_json::json!({}), 500),
        None,
        "The requested learning material does not fit",
    )
    .await
    .err();
    let Some(AppError::PromptExceedsWindow { message, .. }) = error else {
        panic!("expected the backend's refusal, got {error:?}");
    };
    assert_eq!(message, NUMBERED_REFUSAL);
}

#[tokio::test]
async fn source_room_is_what_the_planner_leaves_under_the_ceiling() {
    let llm = recorder(32_000);
    let small = structured("Teach.", "{}".into(), serde_json::json!({}), 4000);
    assert_eq!(source_room(&llm, &small, 7000), 7000);
    let crowded = structured("Teach.", "x".repeat(100_000), serde_json::json!({}), 4000);
    assert!(source_room(&llm, &crowded, 7000) < 7000);
    let overflowing = structured("Teach.", "x".repeat(200_000), serde_json::json!({}), 4000);
    assert_eq!(source_room(&llm, &overflowing, 7000), 0);
    assert!(!fits(&llm, &overflowing).await);
}

/// Counts exactly at two characters a token where the estimate assumes four,
/// as on notation-heavy material.
struct Dense {
    window: usize,
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Dense {
    async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text("{}"))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Dense {
    fn model_name(&self) -> &str {
        "dense"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::TokenCounting for Dense {
    fn count_tokens(&self, text: &str) -> usize {
        text.chars().count() / 4
    }

    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        Ok(text.chars().count() / 2)
    }

    fn counts_tokens_exactly(&self) -> bool {
        true
    }
}

impl lattice_core::application::ports::BackendTelemetry for Dense {}

impl lattice_core::application::ports::PromptCacheControl for Dense {}

/// A request carrying `room` estimate tokens of material.
fn carrying(room: usize) -> GroundedRequest {
    structured(
        "Return JSON.",
        format!("{{\"material\":\"{}\"}}", "x".repeat(room * 4)),
        serde_json::json!({}),
        500,
    )
}

#[tokio::test]
async fn material_the_estimate_fits_and_the_exact_count_does_not_is_refused_by_fits() {
    let llm = Dense { window: 8_192 };
    let request = carrying(source_room(&llm, &carrying(0), usize::MAX));
    let estimated = grounded_generation::estimate(&llm, &request);
    assert!(estimated.is_ok_and(|measured| measured.fits()));
    assert!(!fits(&llm, &request).await);
}

/// The outline fixture behind a context window of `window` tokens.
struct Windowed {
    inner: crate::lessons::course_generation_tests::Model,
    window: usize,
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Windowed {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.inner.complete(request).await
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Windowed {
    fn model_name(&self) -> &str {
        "Ornith-1.5-9B"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(
        &self,
        schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        self.inner.enforces(schema)
    }
}

impl lattice_core::application::ports::TokenCounting for Windowed {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for Windowed {}

impl lattice_core::application::ports::PromptCacheControl for Windowed {}

/// The error an outline for `goal` fails with on a model with `window` tokens.
async fn outline_error(window: usize, goal: String) -> String {
    use crate::dto::LearningCourseDepth;
    use crate::lessons::course_generation_tests::{outline, request};
    let llm = Windowed {
        inner: outline(4, 3),
        window,
    };
    let mut asked = request(LearningCourseDepth::Course);
    asked.goal = goal;
    let pool = crate::tests::pool().await.unwrap();
    let db = lattice_core::shared::persistence::Database::new(pool);
    crate::service::generate(
        &crate::repository::LearningRepository::new(db),
        &crate::outline_draft::DraftRunRegistry::new(),
        &llm,
        asked,
        vec![],
    )
    .await
    .err()
    .map(|error| error.to_string())
    .unwrap_or_default()
}

#[tokio::test]
async fn a_course_description_too_long_for_a_big_enough_window_says_to_shorten_it() {
    let enough = crate::model_requirements::outline(Some(crate::dto::LearningCourseDepth::Course))
        .min_context_tokens
        .unwrap();
    let error = outline_error(enough, "Learn statistics. ".repeat(20_000)).await;

    assert!(
        error
            .to_lowercase()
            .contains("shorten the course description"),
        "{error}"
    );
    assert!(
        !error.contains("Raise your Learning model's context length"),
        "{error}"
    );
}

#[test]
fn authoring_options_use_medium_reasoning_while_answer_options_stay_low() {
    assert_eq!(answer_options().reasoning_effort.as_deref(), Some("low"));
    assert_eq!(
        authoring_options().reasoning_effort.as_deref(),
        Some("medium")
    );
}

#[tokio::test]
async fn a_window_that_is_itself_too_small_still_says_to_raise_it() {
    let error = outline_error(512, "Learn statistics".into()).await;

    assert!(
        error.contains("Raise your Learning model's context length in Settings"),
        "{error}"
    );
}
