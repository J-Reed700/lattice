//! The authoring prompt: what one lesson is written from. One typed value is
//! both the request the writer's stages are built from and, saved as JSON, the
//! prompt that teaching review, verification and a resumed job read.

use super::super::evidence::Covered;
use super::course_context;
use super::requirements::{requirements, Answering};
use crate::dto::{LearningLessonDto, LearningProgramDto, LearningSourceDto};
use crate::lessons::course_plan::CoursePlan;
use crate::lessons::shape::{self, ShapePolicy};
use crate::planning::course_depth::DepthPolicy;
use crate::reference_collection::ReferenceCollection;
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// What every lesson is asked for.
const TASK: &str =
    "Prepare one substantial course lesson with teaching, worked applications, and independent practice";

/// The course and the lesson's place in it: what the writer reads before the
/// lesson's sources.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Brief {
    task: String,
    program_goal: String,
    prior_knowledge: String,
    /// The course's depth in words, or none for a course whose depth is not described.
    course_depth: Option<String>,
    course_sequence: Value,
    current_module: Option<Value>,
    lesson: Value,
}

impl Brief {
    /// The brief of `lesson` in `program`, whose course plan is `plan`.
    fn of(program: &LearningProgramDto, lesson: &LearningLessonDto, plan: &CoursePlan) -> Self {
        let current_module = program
            .modules
            .iter()
            .find(|module| module.lessons.iter().any(|item| item.id == lesson.id))
            .map(|module| {
                json!({
                    "title": module.title,
                    "summary": module.summary,
                    "outcomes": module.outcomes,
                    "lessonSequence": module
                        .lessons
                        .iter()
                        .map(|item| json!({"title": item.title, "objective": item.objective, "current": item.id == lesson.id}))
                        .collect::<Vec<_>>(),
                })
            });
        Self {
            task: TASK.to_owned(),
            program_goal: program.summary.goal.clone(),
            prior_knowledge: program.prior_knowledge.clone(),
            course_depth: DepthPolicy::of(program.course_depth)
                .guidance()
                .map(str::to_owned),
            course_sequence: course_context(program, &lesson.id, plan),
            current_module,
            lesson: json!({
                "title": lesson.title,
                "objective": lesson.objective,
                "estimatedMinutes": lesson.estimated_minutes,
            }),
        }
    }

    /// The brief's fields in order, as a request shows them.
    pub(super) fn fields(&self) -> Result<Map<String, Value>> {
        match serde_json::to_value(self) {
            Ok(Value::Object(fields)) => Ok(fields),
            Ok(_) => Err(AppError::InternalError(
                "A lesson brief is not an object.".into(),
            )),
            Err(error) => Err(AppError::InternalError(error.to_string())),
        }
    }
}

/// A source as the saved prompt numbers it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Numbered {
    source_index: usize,
    title: String,
    url: Option<String>,
    excerpt: String,
}

/// What one lesson is written from: its brief, the sources its evidence was
/// packed into, the topics they cover, the catalog of every reference, the
/// lesson's shape and what the lesson is held to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LessonPrompt {
    #[serde(flatten)]
    pub(super) brief: Brief,
    sources: Vec<Numbered>,
    pub(super) evidence_by_topic: Vec<Covered>,
    pub(super) reference_catalog: Value,
    /// Read under `shape::WORDS` by teaching review.
    pub(super) lesson_shape: Vec<String>,
    requirements: Value,
}

impl LessonPrompt {
    /// The prompt for `lesson` of `program` before any evidence is packed: no
    /// sources and no topics, beside the catalog of `references`.
    pub(super) fn of(
        llm: &dyn LLMPort,
        program: &LearningProgramDto,
        lesson: &LearningLessonDto,
        plan: &CoursePlan,
        references: &ReferenceCollection<'_>,
        policy: &dyn ShapePolicy,
    ) -> Self {
        Self {
            brief: Brief::of(program, lesson, plan),
            sources: Vec::new(),
            evidence_by_topic: Vec::new(),
            reference_catalog: references.catalog(llm),
            lesson_shape: policy.asked(shape::Phase::Draft),
            requirements: requirements(Answering::Stored { grounded: true }),
        }
    }

    /// This prompt with `sources` as its evidence, `topics` naming the sources
    /// that cover each, beside the catalog of `references`.
    pub(super) fn with_evidence(
        &self,
        llm: &dyn LLMPort,
        references: &ReferenceCollection<'_>,
        sources: &[LearningSourceDto],
        topics: Vec<Covered>,
    ) -> Self {
        Self {
            brief: self.brief.clone(),
            sources: sources
                .iter()
                .enumerate()
                .map(|(source_index, source)| Numbered {
                    source_index,
                    title: source.title.clone(),
                    url: source.url.clone(),
                    excerpt: source.excerpt.clone(),
                })
                .collect(),
            evidence_by_topic: topics,
            reference_catalog: references.catalog(llm),
            lesson_shape: self.lesson_shape.clone(),
            requirements: self.requirements.clone(),
        }
    }

    /// What the prompt asks apart from its evidence: the brief, the lesson's
    /// shape and the requirements. Research that saves references changes
    /// the evidence alone.
    pub(super) fn unevidenced(&self) -> impl Serialize + '_ {
        (&self.brief, &self.lesson_shape, &self.requirements)
    }

    /// The prompt as it is saved with the draft and read by review and verification.
    pub(super) fn stored(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|error| AppError::InternalError(error.to_string()))
    }

    /// A prompt [`Self::stored`] saved.
    pub(super) fn read(stored: &str) -> Result<Self> {
        serde_json::from_str(stored).map_err(|error| AppError::InternalError(error.to_string()))
    }
}
