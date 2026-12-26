//! What each learning job needs from the Learning model, and the refusal a
//! model gets when its window is smaller. The planner never reserves more
//! than half a window for the answer, so a job reserving `n` answer tokens
//! needs a window of at least `2n`. Requirements go to `learning_llm`, which
//! can refuse before loading; [`ensure_window`] checks the loaded model before
//! any research or model call is spent.

use crate::dto::LearningCourseDepth;
use crate::generation::{recall_output_tokens, LESSON_OUTPUT_RESERVE};
use crate::outline_review::FINDINGS_ANSWER_TOKENS;
use crate::planning::course_depth::DepthPolicy;
use crate::recall::deck_output_tokens;
use lattice_core::application::ports::llm_port::ModelRequirements;
use lattice_core::application::ports::ModelCapabilities;
use lattice_core::shared::error::{AppError, Result};

/// The smallest window in which the planner reserves `output_tokens` for the
/// answer in full.
fn window_reserving(output_tokens: usize) -> usize {
    output_tokens.saturating_mul(2)
}

fn reserving(output_tokens: usize) -> ModelRequirements {
    ModelRequirements {
        min_context_tokens: Some(window_reserving(output_tokens)),
        ..ModelRequirements::default()
    }
}

/// Writing a lesson: its answer is the whole lesson.
pub fn lesson_preparation() -> ModelRequirements {
    reserving(LESSON_OUTPUT_RESERVE)
}

/// Drafting the outline of a course of `depth`: the outline is the answer, and
/// its size follows the course's depth.
pub fn outline(depth: Option<LearningCourseDepth>) -> ModelRequirements {
    reserving(DepthPolicy::of(depth).outline_output_tokens())
}

/// Repairing a saved outline: the answers a repair asks for in one piece are
/// a review's and a module rewrite's, each at least `FINDINGS_ANSWER_TOKENS`,
/// and none writes the outline whole, so the course's depth does not set it.
pub fn outline_repair() -> ModelRequirements {
    reserving(FINDINGS_ANSWER_TOKENS)
}

/// A study deck of `card_count` cards, written in one answer.
pub fn study_deck(card_count: usize) -> ModelRequirements {
    reserving(deck_output_tokens(card_count))
}

/// A study deck from a conversation's verified claims: its claims are
/// counted only once they are read, and each request carries as many of
/// them as the window holds.
pub fn conversation_study_deck() -> ModelRequirements {
    ModelRequirements::default()
}

/// `count` recall drafts for a lesson, written in one answer.
pub fn recall_drafts(count: usize) -> ModelRequirements {
    reserving(recall_output_tokens(count))
}

/// Practice sets and their grading: each call sizes its answer to fit.
pub fn practice() -> ModelRequirements {
    ModelRequirements::default()
}

/// Assessment authoring and grading: each call sizes its answer to fit.
pub fn assessment() -> ModelRequirements {
    ModelRequirements::default()
}

/// Diagnostic probes and their scoring: each call sizes its answer to fit.
pub fn diagnostics() -> ModelRequirements {
    ModelRequirements::default()
}

/// Planning a course's topics, or changing some: each call sizes its answer to fit.
pub fn course_plan() -> ModelRequirements {
    ModelRequirements::default()
}

/// Drill building: each call sizes its answer to fit.
pub fn drills() -> ModelRequirements {
    ModelRequirements::default()
}

/// On-demand deep dive for a lesson section: packs sources to fit beside its
/// fixed answer reservation.
pub fn section_deep_dive() -> ModelRequirements {
    reserving(crate::lessons::deepen::DEEPEN_OUTPUT_TOKENS)
}

/// Short reasoning check for a lesson check or recall response.
pub fn lesson_critique() -> ModelRequirements {
    reserving(crate::lessons::critique::CRITIQUE_OUTPUT_TOKENS)
}

/// Refuses a loaded Learning model whose window is below what `work` needs,
/// naming the model, its window, the window needed and the fix. `work` reads
/// as the subject of a sentence: "Preparing 'Transformers from scratch'".
pub fn ensure_window(
    llm: &dyn ModelCapabilities,
    requirements: &ModelRequirements,
    work: &str,
) -> Result<()> {
    let Some(needed) = requirements.min_context_tokens else {
        return Ok(());
    };
    let window = llm.max_context_tokens();
    if window >= needed {
        return Ok(());
    }
    Err(AppError::InvalidConfig(format!(
        "{work} needs a context window of at least {needed} tokens. Your Learning model, {}, has a {window}-token window. Set its context length in Settings → Models & AI → Models & Roles to Auto or to {needed} or more, or choose a Learning model with a larger window",
        llm.model_name()
    )))
}

#[cfg(test)]
mod tests;
