//! Studio's subject-neutral IPC contract. Answer keys are excluded from lesson DTOs.

use lattice_core::application::services::model_contract::shape::Vocabulary;
use serde::{Deserialize, Serialize};

mod assessment;
mod canvas;
mod memory;
mod practice;
mod programs;
mod sources;
mod tangents;
#[cfg(test)]
mod tests;
mod trust;

pub use super::assessment_engine::{
    LearningAssessmentPurpose, LearningFeedbackTiming, LearningItemFormat, LearningRubricCriterion,
};
pub use assessment::*;
pub use canvas::*;
pub use memory::*;
pub use practice::*;
pub use programs::*;
pub use sources::*;
pub use tangents::*;
pub use trust::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningProgramStatus {
    Draft,
    Active,
}

impl LearningProgramStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
        }
    }

    pub fn parse(raw: &str) -> lattice_core::shared::error::Result<Self> {
        match raw {
            "draft" => Ok(Self::Draft),
            "active" => Ok(Self::Active),
            _ => Err(lattice_core::shared::error::AppError::Database(
                "Invalid learning program status".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPreparation {
    Outline,
    Ready,
}

impl LearningPreparation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Ready => "ready",
        }
    }

    pub fn parse(raw: &str) -> lattice_core::shared::error::Result<Self> {
        match raw {
            "outline" => Ok(Self::Outline),
            "ready" => Ok(Self::Ready),
            _ => Err(lattice_core::shared::error::AppError::Database(
                "Invalid lesson preparation state".into(),
            )),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningBlockKind {
    /// One core idea's mental model, in plain language.
    Explanation,
    /// One concrete case of the idea, worked step by step.
    WorkedExample,
    /// A deceptively similar case beside the idea, and the one feature that
    /// changes the outcome (learning science lessons §3.2).
    Contrast,
    /// A fresh case the learner reasons through and commits an answer to
    /// before the reasoning below `CHECK_REVEAL` is shown (§3.3).
    Check,
    GuidedPractice,
    IndependentPractice,
    Recap,
    /// The learner explains the lesson from memory before the recap (§3.4).
    Reflection,
}
/// The role a lesson's own reviewed question played when the lesson was
/// written; it sets the question's difficulty in the quiz bank.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LessonQuestionKind {
    Practice,
    Quiz,
    Test,
}

impl LessonQuestionKind {
    /// Every kind a prepared lesson asks: it is saved only with a question of
    /// each.
    pub(crate) const ALL: [Self; 3] = [Self::Practice, Self::Quiz, Self::Test];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Practice => "practice",
            Self::Quiz => "quiz",
            Self::Test => "test",
        }
    }
}

/// The words a model writes for a question's role are the words it is saved with.
impl Vocabulary for LessonQuestionKind {
    const WORDS: &'static [(&'static str, Self)] = &[
        (Self::Practice.as_str(), Self::Practice),
        (Self::Quiz.as_str(), Self::Quiz),
        (Self::Test.as_str(), Self::Test),
    ];
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningSourceDto {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub excerpt: String,
    pub acquired_at: i64,
}
/// A learner-requested deep dive into one lesson section, with
/// the ids of the course sources it cites.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LearningDeepDiveDto {
    pub content: String,
    pub source_ids: Vec<String>,
}

/// A deep dive saved for one section of a lesson.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LearningSectionDeepDiveDto {
    pub section_index: u32,
    pub deep_dive: LearningDeepDiveDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningBlockDto {
    pub kind: LearningBlockKind,
    pub title: String,
    pub body: String,
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub rubric: Vec<LearningPracticeCriterionDto>,
    #[serde(default)]
    pub check: Option<LearningCheckDto>,
}
/// A check section's two halves: the case the learner reasons through, and
/// what is revealed once they commit an answer.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LearningCheckDto {
    pub question: String,
    pub reveal: String,
}
impl LearningBlockDto {
    /// A block; a check block carries its halves as `split_check` reads its body.
    pub fn new(
        kind: LearningBlockKind,
        title: String,
        body: String,
        source_ids: Vec<String>,
        rubric: Vec<LearningPracticeCriterionDto>,
    ) -> Self {
        let check = (kind == LearningBlockKind::Check)
            .then(|| crate::generation::split_check(&body))
            .flatten()
            .map(|(question, reveal)| LearningCheckDto {
                question: question.to_owned(),
                reveal: reveal.to_owned(),
            });
        Self {
            kind,
            title,
            body,
            source_ids,
            rubric,
            check,
        }
    }
}
/// One of the six questions the lesson's prose step writes and reviews; it
/// joins the lesson's quiz bank when the lesson is published.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LessonQuestion {
    pub id: String,
    pub kind: LessonQuestionKind,
    pub prompt: String,
    pub options: Vec<String>,
    pub source_ids: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningLessonDto {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub estimated_minutes: i64,
    pub preparation: LearningPreparation,
    pub blocks: Vec<LearningBlockDto>,
    /// The sections that can take a deep dive now. The backend decides which;
    /// a reader of the lesson does not repeat the rule.
    pub deepenable: Vec<u32>,
    /// The deep dives saved for the lesson's sections that are still as they were written from.
    pub deep_dives: Vec<LearningSectionDeepDiveDto>,
    pub completed: bool,
}
impl LearningLessonDto {
    /// The source versions the lesson cites: its sections', then its deep
    /// dives', in order, a version cited twice listed twice.
    pub(crate) fn cited_source_ids(&self) -> impl Iterator<Item = &str> {
        self.blocks
            .iter()
            .flat_map(|block| &block.source_ids)
            .chain(
                self.deep_dives
                    .iter()
                    .flat_map(|dive| &dive.deep_dive.source_ids),
            )
            .map(String::as_str)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningModuleDto {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub outcomes: Vec<String>,
    pub lessons: Vec<LearningLessonDto>,
    #[serde(default)]
    pub prerequisite_module_ids: Vec<String>,
    #[serde(default)]
    pub project: Option<LearningProjectMilestoneDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[cfg_attr(any(test, feature = "test-support"), derive(PartialEq))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningProjectMilestoneDto {
    pub title: String,
    pub brief: String,
    pub deliverables: Vec<String>,
    pub success_criteria: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningProgramSummaryDto {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub status: LearningProgramStatus,
    pub revision: i64,
    pub module_count: i64,
    pub lesson_count: i64,
    pub completed_lessons: i64,
    pub current_lesson_id: Option<String>,
    pub created_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningProgramDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline_review: Option<super::outline_draft::LearningOutlineReviewDto>,
    pub summary: LearningProgramSummaryDto,
    pub prior_knowledge: String,
    pub minutes_per_session: i64,
    /// See [`LearningCourseDepth`] for what a course without a depth means.
    pub course_depth: Option<LearningCourseDepth>,
    pub model_name: String,
    pub modules: Vec<LearningModuleDto>,
    pub sources: Vec<LearningSourceDto>,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GenerateLearningProgramRequestDto {
    pub goal: String,
    pub prior_knowledge: String,
    pub minutes_per_session: i64,
    pub document_ids: Vec<String>,
    pub source_urls: Vec<String>,
    /// Omitted by older clients; see [`LearningCourseDepth`] for what that means.
    #[serde(default)]
    pub course_depth: Option<LearningCourseDepth>,
}

/// How far a course goes into its subject: a focused course stays on the
/// learner's goal, a course builds from the core ideas into practice, and a
/// deep dive goes into what the ideas rest on. A course without a depth is one
/// saved before courses kept their depth, or requested by a client that omits
/// it. `DepthPolicy` is the one place that says what a depth, or no depth,
/// implies for planning and teaching a course.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningCourseDepth {
    Focused,
    Course,
    DeepDive,
}

impl LearningCourseDepth {
    /// Every depth, shallowest first.
    pub(crate) const ALL: [Self; 3] = [Self::Focused, Self::Course, Self::DeepDive];

    /// The depth's serialized name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Focused => "focused",
            Self::Course => "course",
            Self::DeepDive => "deep_dive",
        }
    }

    /// The depth named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|depth| depth.as_str() == name)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AcceptLearningProgramRequestDto {
    pub program_id: String,
    pub expected_revision: i64,
    pub title: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PrepareLearningLessonRequestDto {
    pub program_id: String,
    pub lesson_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PrepareLearningModuleRequestDto {
    pub program_id: String,
    pub module_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PrepareLearningAheadRequestDto {
    pub program_id: String,
    pub lesson_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompleteLearningLessonRequestDto {
    pub program_id: String,
    pub lesson_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeepenLearningSectionRequestDto {
    pub program_id: String,
    pub lesson_id: String,
    pub section_index: u32,
    pub focus: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeepenLearningSectionResultDto {
    pub lesson_id: String,
    pub section_index: u32,
    pub deep_dive: LearningDeepDiveDto,
}
/// What a learner wrote, and which part of the lesson it answers.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LessonResponseDto {
    /// The learner's answer to the check at `section_index`.
    Check {
        #[serde(rename = "sectionIndex")]
        section_index: u32,
        #[serde(rename = "learnerResponse")]
        learner_response: String,
    },
    /// The learner's explanation of the lesson from memory.
    FromMemory {
        #[serde(rename = "learnerResponse")]
        learner_response: String,
    },
}

impl LessonResponseDto {
    /// What the learner wrote.
    pub fn learner_response(&self) -> &str {
        match self {
            Self::Check {
                learner_response, ..
            }
            | Self::FromMemory { learner_response } => learner_response,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CritiqueLessonResponseRequestDto {
    pub program_id: String,
    pub lesson_id: String,
    pub response: LessonResponseDto,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LessonCritiqueVerdict {
    Solid,
    Partial,
    Misconception,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LessonResponseCritiqueDto {
    pub verdict: LessonCritiqueVerdict,
    pub summary: String,
    pub strengths: Vec<String>,
    pub gaps: Vec<String>,
    pub follow_up_question: Option<String>,
}

// Validated internal generation types. Never export answer keys before submission.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LessonAnswerKey {
    pub question_id: String,
    pub correct_index: usize,
    pub explanation: String,
    /// One reason per option, in the writer's order: the right option's is
    /// empty, each wrong option's says why it fails. Empty when the lesson
    /// was written without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rationales: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedLearningLesson {
    pub verification: Option<super::content_verification::LessonVerificationReport>,
    pub blocks: Vec<LearningBlockDto>,
    pub questions: Vec<LessonQuestion>,
    pub keys: Vec<LessonAnswerKey>,
}
