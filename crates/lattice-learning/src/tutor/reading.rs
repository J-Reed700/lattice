//! What one `read_lesson` call reads, chosen once from the names the model
//! wrote.

use super::course_turn::CourseTurn;
use super::names::{Lesson, Section};
use crate::dto::{LearningLessonDto, LearningModuleDto};
use crate::lessons::ready_lesson::find_lesson;
use lattice_core::application::services::model_contract::shown::Picked;
use lattice_core::shared::error::{AppError, Result};

/// The parameter of `read_lesson` that names the lesson.
pub(super) const LESSON: &str = "lesson";

/// The parameter of `read_lesson` that names one section.
pub(super) const SECTION: &str = "section";

/// How much of a lesson a call reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extent {
    /// Every section.
    Whole,
    /// The section at this place in the lesson the reading holds.
    Section(u32),
}

/// What one call reads: a lesson of the course and how much of it. It is the
/// one value that says so, so a section is never read from a lesson it is not in.
pub(super) struct Reading<'p> {
    pub module: &'p LearningModuleDto,
    pub lesson: &'p LearningLessonDto,
    pub extent: Extent,
}

impl Reading<'_> {
    /// What is read, as a closing note names it.
    pub(super) fn what(&self) -> &'static str {
        match self.extent {
            Extent::Whole => "lesson",
            Extent::Section(_) => "section",
        }
    }

    /// The parameter and the bracketed name that read this again: a section by
    /// its own name, which says which lesson it is in, else the lesson.
    pub(super) fn named(&self, turn: &CourseTurn) -> Result<(&'static str, String)> {
        match self.extent {
            Extent::Whole => Ok((LESSON, turn.name(Lesson(self.lesson.id.clone()))?)),
            Extent::Section(index) => Ok((SECTION, turn.section_name(&self.lesson.id, index)?)),
        }
    }
}

impl CourseTurn {
    /// What a call reads, from the lesson and the section the model named, when
    /// it named them. A section's name says which lesson it is in, so a section
    /// can be named alone; named beside a lesson it has to be one of that
    /// lesson's. Naming neither reads the lesson this turn is about.
    pub(super) async fn reading(
        &self,
        lesson: Option<Picked<Lesson>>,
        section: Option<Picked<Section>>,
    ) -> Result<Reading<'_>> {
        let program = self.program().await?;
        match (lesson, section) {
            (Some(lesson), Some(section)) if lesson.reference != section.reference.lesson => {
                Err(AppError::InvalidInput(format!(
                    "{} is a section of another lesson than {}. A section's name says \
                     which lesson it is in: give the section alone, or the lesson alone.",
                    section.handle.bracketed(),
                    lesson.handle.bracketed()
                )))
            }
            (_, Some(section)) => {
                let (module, lesson) = find_lesson(program, &section.reference.lesson)?;
                Ok(Reading {
                    module,
                    lesson,
                    extent: Extent::Section(section.reference.index),
                })
            }
            (lesson, None) => {
                let named = lesson.as_ref().map(|lesson| lesson.reference.as_str());
                let (module, lesson) = self.lesson_meant(program, named, "read")?;
                Ok(Reading {
                    module,
                    lesson,
                    extent: Extent::Whole,
                })
            }
        }
    }
}
