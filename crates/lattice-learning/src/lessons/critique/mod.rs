//! Lightweight AI reasoning checks for lesson `check` and `from_memory` responses.

mod contract;
mod exercise;
#[cfg(test)]
mod tests;

use crate::dto::{CritiqueLessonResponseRequestDto, LessonResponseCritiqueDto, LessonResponseDto};
use crate::lessons::structured_call::Asking;
use crate::model_call;
use crate::repository::LearningRepository;
use contract::{CritiqueInput, LessonResponseCritique};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::ask::{self, ask, Settled};
use lattice_core::application::services::model_contract::shown::Scope;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::text::group_digits;

pub(crate) const CRITIQUE_OUTPUT_TOKENS: usize = 1_000;
/// The most characters of a learner's own words a critique reads. Exported to
/// the frontend, whose answer field stops at it.
pub const MAX_LEARNER_RESPONSE_CHARS: usize = 12_000;
/// Completes "Accept this course before {}." and "Prepare the lesson before {}.".
const DOING: &str = "checking your reasoning";

/// What the learner wrote, trimmed; refused when it is empty or too long to read.
fn learner_response(request: &CritiqueLessonResponseRequestDto) -> Result<&str> {
    let written = request.response.learner_response().trim();
    if written.is_empty() {
        return Err(AppError::InvalidInput(
            "Write your answer first so it can be checked.".into(),
        ));
    }
    if written.chars().count() > MAX_LEARNER_RESPONSE_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Shorten your response to {} characters or fewer before checking it.",
            group_digits(MAX_LEARNER_RESPONSE_CHARS as u64)
        )));
    }
    Ok(written)
}

/// Evaluates a learner's check answer or from-memory recall explanation against
/// the prepared lesson's verified text. Nothing unverified is compared with.
pub async fn critique_response(
    database: &Database,
    llm: &dyn LLMPort,
    request: &CritiqueLessonResponseRequestDto,
) -> Result<LessonResponseCritiqueDto> {
    let learner_response = learner_response(request)?;
    let lesson = LearningRepository::new(database.clone())
        .ready_lesson(&request.program_id, &request.lesson_id, DOING)
        .await?;
    let judged_against = match &request.response {
        LessonResponseDto::Check { section_index, .. } => exercise::check(&lesson, *section_index)?,
        LessonResponseDto::FromMemory { .. } => exercise::from_memory(llm, &lesson)?,
    };
    let input = CritiqueInput::of(&lesson, judged_against, learner_response);
    let asking = Asking {
        progress: None,
        reasoning: None,
    };
    let said = match ask::<LessonResponseCritique>(
        llm,
        &asking,
        &mut Scope::for_question(),
        &input,
        &model_call::answer_options(),
    )
    .await?
    {
        Settled::Answered(said) => said,
        Settled::Unanswered(why) => return Err(ask::failed(&why)),
    };
    Ok(said.critique())
}
