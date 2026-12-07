//! The exercise a learner's answer is judged against, built from the lesson's
//! verified text and nothing else.

use super::contract::Exercise;
use crate::dto::LearningBlockKind;
use crate::lessons::ready_lesson::ReadyLesson;
use crate::reference_collection::item_tokens;
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::packed::Packed;
use lattice_core::application::services::model_contract::shown::Told;
use lattice_core::shared::error::{AppError, Result};
use serde_json::{json, Value};

/// The check at `section_index`, as the lesson's verified text holds it.
pub(super) fn check(lesson: &ReadyLesson, section_index: u32) -> Result<Exercise> {
    let section = lesson.section(section_index)?;
    if section.block.kind != LearningBlockKind::Check {
        return Err(AppError::InvalidInput(
            "Only check sections can be evaluated as a check response.".into(),
        ));
    }
    section
        .verified_text()
        .and_then(crate::generation::split_check)
        .filter(|(question, reveal)| !question.trim().is_empty() && !reveal.trim().is_empty())
        .map(|(question, reveal)| Exercise::Check {
            section_title: Told(section.block.title.clone()),
            question: Told(question.trim().to_owned()),
            reference_reasoning: Told(reveal.trim().to_owned()),
        })
        .ok_or_else(|| {
            AppError::InvalidInput(
                "This check has no verified question and answer to evaluate against.".into(),
            )
        })
}

/// The lesson's explaining sections and recap that have verified text, for recall from memory.
pub(super) fn from_memory(llm: &dyn LLMPort, lesson: &ReadyLesson) -> Result<Exercise> {
    let sections: Vec<Told<Value>> = lesson
        .sections()
        .iter()
        .filter(|section| section.block.kind.explains())
        .filter_map(|section| {
            let body = section.verified_text()?;
            Some(Told(
                json!({"kind": section.block.kind, "title": section.block.title, "body": body}),
            ))
        })
        .collect();
    if sections.is_empty() {
        return Err(AppError::InvalidInput(
            "This lesson has no verified text to recall yet.".into(),
        ));
    }
    let key_takeaways = lesson
        .sections()
        .iter()
        .find(|section| section.block.kind == LearningBlockKind::Recap)
        .and_then(|section| section.verified_text())
        .map(|text| Told(text.to_owned()));
    Ok(Exercise::FromMemory {
        key_takeaways,
        explaining_sections: sections.len(),
        key_sections: Packed::new(sections, |section| item_tokens(llm, &section.0)),
    })
}
