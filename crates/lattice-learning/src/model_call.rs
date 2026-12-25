//! Learning's structured model calls. Every generator sends its strict-JSON
//! request through the grounded-generation service, which divides the model's
//! window; a generator states only its answer reservation, priority and
//! schema. Material is fitted, not refused: it is sized to the room the rest of
//! a request leaves ([`source_room`]), and the answer layer cuts it further
//! where a contract says how. No learning call has a wall-clock limit; stall
//! detection, the output reservation and cancellation end calls instead.

use lattice_core::application::ports::llm_port::ANSWER_EFFORT;
use lattice_core::application::ports::LLMPort;
pub(crate) use lattice_core::application::services::grounded_generation::fits;
use lattice_core::application::services::grounded_generation::{
    self, CallOptions, GroundedGenerationError, GroundedOutput, GroundedRequest, Streaming,
};
pub use lattice_core::shared::error::ErrorClass;
use lattice_core::shared::error::{AppError, Result};

/// Whether authoring calls (outline and lesson drafts and their reviews) work
/// through the task in prose before the schema-constrained answer: asking for
/// the format while reasoning costs small models their structured-output
/// accuracy.
pub(crate) const REASON_FIRST_AUTHORING: bool = true;

/// The same for short checks that choose among fixed verdicts. Their answer
/// is a label and a sentence, so a prose step would roughly double their
/// latency for little gain.
pub(crate) const REASON_FIRST_CLASSIFIERS: bool = false;

/// The options of a learning call that answers in a structure.
pub(crate) fn answer_options() -> CallOptions {
    CallOptions {
        reasoning_effort: Some(ANSWER_EFFORT.to_owned()),
        ..Default::default()
    }
}

/// The options of a substantive authoring call (course outlines and lessons),
/// which needs balanced reasoning rather than classifier-grade low effort.
pub(crate) fn authoring_options() -> CallOptions {
    CallOptions {
        reasoning_effort: Some("medium".to_owned()),
        ..Default::default()
    }
}

/// Send `request`, already tagged by its caller, with no elapsed-time limit. A
/// request the model's window cannot hold is never sent: the learner cannot
/// trim learning material, so it fails as [`window_too_small`] with `what`,
/// which says what does not fit.
pub(crate) async fn send_tagged(
    llm: &dyn LLMPort,
    mut request: GroundedRequest,
    streaming: Option<&Streaming<'_>>,
    what: &str,
) -> Result<GroundedOutput> {
    request.call.time_budget = None;
    request.call.no_time_limit = true;
    let result = match streaming {
        Some(streaming) => grounded_generation::generate_streaming(llm, request, streaming).await,
        None => grounded_generation::generate(llm, request).await,
    };
    result.map_err(|error| match error {
        GroundedGenerationError::Budget(_) => window_too_small(llm, what),
        GroundedGenerationError::Model(error) => error,
    })
}

/// The refusal for material that does not fit the Learning model's window:
/// `what` says what does not fit, and the message names the model, its
/// window and the fix. Its own error, because the window is a setting, not
/// something the learner typed and not a missing model.
pub(crate) fn window_too_small(llm: &dyn LLMPort, what: &str) -> AppError {
    AppError::WindowTooSmall(format!(
        "{what} in {}'s {}-token context window. Raise your Learning model's context length in Settings → Models & AI → Models & Roles, or choose a Learning model with a larger window",
        llm.model_name(),
        llm.max_context_tokens()
    ))
}

/// The room the planner leaves for source material once `request` — the
/// prompt without its sources — and the answer's reservation are paid for,
/// at most `ceiling`. Zero when the request does not fit at all.
pub(crate) fn source_room(llm: &dyn LLMPort, request: &GroundedRequest, ceiling: usize) -> usize {
    grounded_generation::evidence_room(llm, request).map_or(0, |room| room.min(ceiling))
}

#[cfg(test)]
#[path = "model_call_tests.rs"]
mod tests;
