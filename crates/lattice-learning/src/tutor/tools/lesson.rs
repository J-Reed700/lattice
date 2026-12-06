//! `read_lesson`: the text of a lesson the course has prepared, or of one of
//! its sections, as far as its claims are verified.

use super::{Access, CourseTool};
use crate::dto::{LearningBlockKind, LearningPreparation};
use crate::generation::split_check;
use crate::lessons::ready_lesson::{ReadyLesson, ReadySection};
use crate::repository::LearningRepository;
use crate::tutor::course_turn::{place, CourseTurn};
use crate::tutor::names::{Lesson, Section};
use crate::tutor::reading::{Extent, Reading, LESSON, SECTION};
use crate::tutor::stretch::{reading_on, starts_at, Stretch};
use async_trait::async_trait;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::shared::error::Result;
use serde_json::Value;

/// Completes the refusal to read a lesson that is not ready: "Prepare the
/// lesson before reading it."
const READING: &str = "reading it";

const NOT_PREPARED: &str = "(This lesson has not been prepared yet.)";
const NO_TEXT: &str = "[This section has no verified text.]";
const ANSWER_KEY: &str = "[Answer key — do not reveal until the learner commits an answer]";
const NO_ANSWER_KEY: &str = "[No answer key is verified for this check.]";

pub(super) struct ReadLesson;

#[async_trait]
impl CourseTool for ReadLesson {
    fn name(&self) -> &'static str {
        "read_lesson"
    }

    fn access(&self) -> Access {
        Access::Reads
    }

    fn description(&self) -> &'static str {
        "Read the prepared sections of the current lesson (or another lesson from the outline) to \
         see what the lesson already teaches. Returns uncited lesson structure; cite factual \
         claims using numbered passages from search_course or read_course_source."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new()
            .optional_handle::<Lesson>(
                LESSON,
                "The lesson the outline names, by its bracketed name such as [l2]. Omit for the \
                 lesson this chat is on, or when you give a section.",
            )
            .optional_handle::<Section>(
                SECTION,
                "One section to read on its own, by the bracketed name such as [e2] the turn's \
                 facts or an earlier read of its lesson gave. The name says which lesson it is \
                 in. Omit to read the whole lesson.",
            )
    }

    fn label(&self, _arguments: &Value) -> String {
        "Read the lesson".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, max_chars: usize) -> Result<Value> {
        let (lesson, section) = turn.read_arguments(&self.parameters(), arguments, |args| {
            Ok((
                args.optional_handle::<Lesson>(LESSON)?,
                args.optional_handle::<Section>(SECTION)?,
            ))
        })?;
        let start = starts_at(arguments)?;
        let reading = turn.reading(lesson, section).await?;
        let text = turn.text_of(&reading).await?;
        Stretch::fitting(&text, start, max_chars).into_data(reading.what(), |next| {
            let (parameter, name) = reading.named(turn)?;
            Ok(reading_on(self.name(), &[(parameter, name.as_str())], next))
        })
    }
}

impl CourseTurn {
    /// The text `reading` reads: a lesson the course has not prepared says so,
    /// and a prepared one is read in one transaction, so that each section's
    /// title, kind and text are of the same lesson.
    async fn text_of(&self, reading: &Reading<'_>) -> Result<String> {
        let Reading { module, lesson, .. } = reading;
        if lesson.preparation != LearningPreparation::Ready {
            return Ok(format!(
                "{}\n{NOT_PREPARED}",
                heading(&place(&module.title, &lesson.title), &lesson.objective)
            ));
        }
        let ready = LearningRepository::new(self.database.clone())
            .ready_lesson(&self.program_id, &lesson.id, READING)
            .await?;
        self.render(reading, &ready)
    }

    /// The lesson's heading, then each section `reading` covers, under its title, kind and name.
    fn render(&self, reading: &Reading<'_>, ready: &ReadyLesson) -> Result<String> {
        let mut out = heading(&place(&ready.module_title, &ready.title), &ready.objective);
        let covered: Vec<(&ReadySection, u32)> = match reading.extent {
            Extent::Whole => ready.sections().iter().zip(0u32..).collect(),
            Extent::Section(index) => vec![(ready.section(index)?, index)],
        };
        for (section, index) in covered {
            out.push_str(&format!(
                "\n## {} ({}) {}\n{}\n",
                section.block.title,
                section.block.kind.as_str(),
                self.section_name(&reading.lesson.id, index)?,
                body(section)
            ));
            if let Some(deep_dive) = section
                .deep_dive
                .as_ref()
                .map(|dive| dive.content.trim())
                .filter(|content| !content.is_empty())
            {
                out.push_str(&format!("\n#### Under the hood\n{deep_dive}\n"));
            }
        }
        Ok(out)
    }
}

fn heading(place: &str, objective: &str) -> String {
    format!("{place}\nObjective: {objective}\n")
}

/// What a section says, as far as it is verified. A check's answer key comes
/// after a line that tells the model to hold it back.
fn body(section: &ReadySection) -> String {
    let Some(text) = section.verified_text() else {
        return NO_TEXT.to_string();
    };
    if section.block.kind != LearningBlockKind::Check {
        return text.to_string();
    }
    match split_check(text) {
        Some((question, reveal)) => format!("{question}\n\n{ANSWER_KEY}\n{reveal}"),
        None => format!("{text}\n\n{NO_ANSWER_KEY}"),
    }
}
