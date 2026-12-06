//! Finding a lesson of a course, holding it to being ready before a learner works in it, and the
//! ready lesson as one read gives it.

pub(crate) mod deepening;

use crate::dto::{
    LearningBlockDto, LearningCourseDepth, LearningDeepDiveDto, LearningLessonDto,
    LearningModuleDto, LearningPreparation, LearningProgramDto, LearningProgramStatus,
};
use deepening::deepenable_text;
use lattice_core::shared::error::{AppError, Result};

/// The refusal of a lesson its course does not have.
pub(crate) fn lesson_not_in_course() -> AppError {
    AppError::NotFound("Lesson does not belong to this learning program.".into())
}

/// The lesson of `program` with id `lesson_id`, and the module that holds it.
pub(crate) fn find_lesson<'a>(
    program: &'a LearningProgramDto,
    lesson_id: &str,
) -> Result<(&'a LearningModuleDto, &'a LearningLessonDto)> {
    lesson_in(program, lesson_id).ok_or_else(lesson_not_in_course)
}

/// The lesson of `program` with this id, and the module it is in, when the
/// program has it.
pub(crate) fn lesson_in<'a>(
    program: &'a LearningProgramDto,
    lesson_id: &str,
) -> Option<(&'a LearningModuleDto, &'a LearningLessonDto)> {
    program.modules.iter().find_map(|module| {
        module
            .lessons
            .iter()
            .find(|lesson| lesson.id == lesson_id)
            .map(|lesson| (module, lesson))
    })
}

/// Refuses work in a course not yet accepted. `doing` completes the refusal:
/// "Accept this course before {doing}."
pub(crate) fn ensure_accepted(status: LearningProgramStatus, doing: &str) -> Result<()> {
    if status != LearningProgramStatus::Active {
        return Err(AppError::InvalidInput(format!(
            "Accept this course before {doing}."
        )));
    }
    Ok(())
}

/// Refuses work in a lesson of a course not yet accepted, or not yet prepared.
pub(crate) fn ensure_ready(
    status: LearningProgramStatus,
    preparation: LearningPreparation,
    doing: &str,
) -> Result<()> {
    ensure_accepted(status, doing)?;
    if preparation != LearningPreparation::Ready {
        return Err(AppError::InvalidInput(format!(
            "Prepare the lesson before {doing}."
        )));
    }
    Ok(())
}

/// A section's verified text, unless it is blank: then the section has no text to read.
fn readable(verified: &str) -> Option<&str> {
    Some(verified).filter(|text| !text.trim().is_empty())
}

/// What a lesson is told of the course it is in.
#[derive(Debug, Clone)]
pub(crate) struct CourseHeading {
    pub(crate) status: LearningProgramStatus,
    pub(crate) goal: String,
    pub(crate) prior_knowledge: String,
    pub(crate) course_depth: Option<LearningCourseDepth>,
}

/// A lesson of an accepted course that is prepared, as one read found it:
/// what the course says about the lesson, and each section with its verified
/// text and the deep dive saved for it that is still valid.
#[derive(Debug, Clone)]
pub(crate) struct ReadyLesson {
    /// Where the course and the lesson stand, as the rule for what can be done in them takes it.
    status: LearningProgramStatus,
    preparation: LearningPreparation,
    pub(crate) goal: String,
    pub(crate) prior_knowledge: String,
    pub(crate) course_depth: Option<LearningCourseDepth>,
    pub(crate) module_title: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    sections: Vec<ReadySection>,
}

/// One section of a ready lesson.
#[derive(Debug, Clone)]
pub(crate) struct ReadySection {
    pub(crate) block: LearningBlockDto,
    /// The section's text as far as its claims are verified.
    pub(crate) verified: String,
    /// The deep dive saved for the section, while it is still as it was written from.
    pub(crate) deep_dive: Option<LearningDeepDiveDto>,
}

impl ReadySection {
    /// The verified text, unless it is blank: the section has no text to read.
    pub(crate) fn verified_text(&self) -> Option<&str> {
        readable(&self.verified)
    }
}

impl ReadyLesson {
    /// `lesson` of the module titled `module_title` in `course`, whose sections'
    /// verified text is `verified`, one for each. Refused unless the course is
    /// accepted and the lesson prepared; `doing` completes the refusal:
    /// "Accept this course before {doing}." or "Prepare the lesson before {doing}.".
    pub(crate) fn of(
        course: CourseHeading,
        module_title: String,
        lesson: LearningLessonDto,
        verified: Vec<String>,
        doing: &str,
    ) -> Result<Self> {
        ensure_ready(course.status, lesson.preparation, doing)?;
        if verified.len() != lesson.blocks.len() {
            return Err(AppError::Database(
                "A lesson's verified text does not match its sections.".into(),
            ));
        }
        let LearningLessonDto {
            title,
            objective,
            preparation,
            blocks,
            deep_dives,
            ..
        } = lesson;
        let sections = blocks
            .into_iter()
            .zip(verified)
            .enumerate()
            .map(|(index, (block, verified))| ReadySection {
                block,
                verified,
                deep_dive: deep_dives
                    .iter()
                    .find(|saved| usize::try_from(saved.section_index).ok() == Some(index))
                    .map(|saved| saved.deep_dive.clone()),
            })
            .collect();
        Ok(Self {
            status: course.status,
            preparation,
            goal: course.goal,
            prior_knowledge: course.prior_knowledge,
            course_depth: course.course_depth,
            module_title,
            title,
            objective,
            sections,
        })
    }

    /// The lesson's sections, in order.
    pub(crate) fn sections(&self) -> &[ReadySection] {
        &self.sections
    }

    /// Section `index`; refused when the lesson has none. The one place that says so.
    pub(crate) fn section(&self, index: u32) -> Result<&ReadySection> {
        usize::try_from(index)
            .ok()
            .and_then(|at| self.sections.get(at))
            .ok_or_else(|| AppError::NotFound("Lesson section not found.".into()))
    }

    /// Section `index` and the verified text a deep dive is written from;
    /// refused unless the section can take a deep dive now.
    pub(crate) fn deepenable_section(&self, index: u32) -> Result<(&ReadySection, &str)> {
        let section = self.section(index)?;
        let text = deepenable_text(
            self.status,
            self.preparation,
            &section.block.kind,
            &section.verified,
        )?;
        Ok((section, text))
    }
}

#[cfg(test)]
mod tests;
