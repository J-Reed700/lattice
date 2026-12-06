//! On-demand, persisted deep dives into the sections of ready lessons.

mod contract;
mod evidence;
#[cfg(test)]
mod tests;

use crate::dto::{
    DeepenLearningSectionRequestDto, DeepenLearningSectionResultDto, LearningDeepDiveDto,
};
use crate::lessons::ready_lesson::deepening::{section_sha256, DEEPENING};
use crate::lessons::structured_call::Asking;
use crate::model_call;
use crate::repository::{LearningRepository, NewDeepDive};
use contract::{DeepDiveInput, SectionDeepDive};
use evidence::{cited_source_ids, Evidence, Lookup};
use lattice_core::application::ports::{LLMPort, WebServiceTrait};
use lattice_core::application::services::model_contract::ask::{self, ask, Settled};
use lattice_core::application::services::model_contract::shown::Scope;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

pub(crate) const DEEPEN_OUTPUT_TOKENS: usize = 2_400;
/// The most characters of focus a learner may ask a deep dive to centre on.
/// Exported to the frontend, whose focus field stops at it.
pub const MAX_DEEP_DIVE_FOCUS_CHARS: usize = 500;

/// The focus the learner named, trimmed; `None` when they named none.
fn focus_of(request: &DeepenLearningSectionRequestDto) -> Result<Option<&str>> {
    let focus = request
        .focus
        .as_deref()
        .map(str::trim)
        .filter(|focus| !focus.is_empty());
    if focus.is_some_and(|focus| focus.chars().count() > MAX_DEEP_DIVE_FOCUS_CHARS) {
        return Err(AppError::InvalidInput(format!(
            "Shorten your focus question to {MAX_DEEP_DIVE_FOCUS_CHARS} characters or fewer."
        )));
    }
    Ok(focus)
}

/// Generates and persists a deep dive into one section of a prepared lesson
/// without mutating `learning_blocks` or `content_revision`. It is grounded in
/// the sources the section and its current deep dive cite, and the course's
/// others; saved sources that are thin, or a focus the learner named, are
/// first supplemented by a search of `web` saved into the course's source
/// library. Refused, before anything is searched or saved, when the request
/// leaves no room for a reference passage.
pub async fn deepen_section(
    database: &Database,
    llm: &dyn LLMPort,
    web: Arc<dyn WebServiceTrait>,
    request: &DeepenLearningSectionRequestDto,
) -> Result<DeepenLearningSectionResultDto> {
    let focus = focus_of(request)?;
    let repo = LearningRepository::new(database.clone());
    let lesson = repo
        .ready_lesson(&request.program_id, &request.lesson_id, DEEPENING)
        .await?;
    let (section, verified_text) = lesson.deepenable_section(request.section_index)?;

    let mut input = DeepDiveInput::of(&lesson, section, verified_text, focus);
    let call = model_call::authoring_options();
    let room = ask::room::<SectionDeepDive>(llm, &input, &call)?;
    if room == 0 {
        return Err(model_call::window_too_small(
            llm,
            "This section and its lesson leave no room for reference passages",
        ));
    }
    let evidence = Evidence { database, llm, web };
    input.passages = evidence
        .passages(
            &Lookup {
                program_id: &request.program_id,
                lesson: &lesson,
                section,
                focus,
            },
            room,
        )
        .await?;

    let asking = Asking {
        progress: None,
        reasoning: None,
    };
    let said = match ask::<SectionDeepDive>(llm, &asking, &mut Scope::for_question(), &input, &call)
        .await?
    {
        Settled::Answered(said) => said,
        Settled::Unanswered(why) => return Err(ask::failed(&why)),
    };
    let content = said.deep_dive.trim().to_owned();
    let source_ids = cited_source_ids(section, &input.passages, &said.cites);
    repo.save_block_deep_dive(&NewDeepDive {
        program_id: &request.program_id,
        lesson_id: &request.lesson_id,
        section_index: request.section_index,
        section_sha256: &section_sha256(&section.block.title, verified_text),
        content: &content,
        source_ids: &source_ids,
    })
    .await?;
    Ok(DeepenLearningSectionResultDto {
        lesson_id: request.lesson_id.clone(),
        section_index: request.section_index,
        deep_dive: LearningDeepDiveDto {
            content,
            source_ids,
        },
    })
}
