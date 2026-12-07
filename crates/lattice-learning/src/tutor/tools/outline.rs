//! `course_outline`: the course's modules and lessons as the learner stands in
//! them, and its sources, each under the name that reads it.

use super::{Access, CourseTool};
use crate::assessment_repository::LearningAssessmentRepository;
use crate::dto::{LearningQuizStatusDto, LearningQuizVerdict};
use crate::source_library::LearningSourceLibraryRepository;
use crate::tutor::course_turn::CourseTurn;
use crate::tutor::names::{Lesson, Source};
use crate::tutor::stretch::{reading_on, starts_at, Stretch};
use async_trait::async_trait;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::shared::error::Result;
use serde_json::Value;
use std::collections::HashMap;
use tracing::warn;

pub(super) struct CourseOutline;

#[async_trait]
impl CourseTool for CourseOutline {
    fn name(&self) -> &'static str {
        "course_outline"
    }

    fn access(&self) -> Access {
        Access::Reads
    }

    fn description(&self) -> &'static str {
        "The course's modules and lessons, which the learner finished, their quiz results, and \
         the sources."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new()
    }

    fn label(&self, _arguments: &Value) -> String {
        "Read the course outline".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, max_chars: usize) -> Result<Value> {
        let start = starts_at(arguments)?;
        let outline = turn.outline().await?;
        Stretch::fitting(&outline, start, max_chars)
            .into_data("outline", |next| Ok(reading_on(self.name(), &[], next)))
    }
}

fn quiz_line(quiz: &LearningQuizStatusDto) -> Option<String> {
    let score = quiz.best.as_ref().map_or_else(String::new, |best| {
        format!(", best {:.0}%", best.score * 100.0)
    });
    match quiz.verdict {
        LearningQuizVerdict::NotTaken => None,
        LearningQuizVerdict::Pending => Some("quiz awaiting its grade".to_string()),
        LearningQuizVerdict::Passed => Some(format!("quiz passed{score}")),
        LearningQuizVerdict::NotPassed => Some(format!("quiz not passed{score}")),
    }
}

impl CourseTurn {
    async fn outline(&self) -> Result<String> {
        let program = self.program().await?;
        let quizzes: HashMap<String, LearningQuizStatusDto> =
            match LearningAssessmentRepository::new(self.database.clone())
                .overview(&self.program_id)
                .await
            {
                Ok(overview) => overview
                    .modules
                    .into_iter()
                    .flat_map(|module| module.lessons)
                    .map(|lesson| (lesson.lesson_id, lesson.quiz))
                    .collect(),
                Err(error) => {
                    warn!(%error, "The outline goes without quiz results");
                    HashMap::new()
                }
            };
        let mut out = format!("{}\n", program.summary.title);
        for (number, module) in program.modules.iter().enumerate() {
            out.push_str(&format!("\nModule {}: {}\n", number + 1, module.title));
            for (index, lesson) in module.lessons.iter().enumerate() {
                let finished = lesson.completed.then_some("finished".to_string());
                let quiz = quizzes.get(&lesson.id).and_then(quiz_line);
                let state = [finished, quiz]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(", ");
                let state = if state.is_empty() {
                    String::new()
                } else {
                    format!(" [{state}]")
                };
                out.push_str(&format!(
                    "  {}.{} {}{state} {}\n",
                    number + 1,
                    index + 1,
                    lesson.title,
                    self.name(Lesson(lesson.id.clone()))?
                ));
            }
        }
        let sources = LearningSourceLibraryRepository::new(self.database.clone())
            .active_versions(&self.program_id)
            .await?;
        if !sources.is_empty() {
            out.push_str("\nSources:\n");
            for source in sources {
                out.push_str(&format!(
                    "  {} {}\n",
                    source.title,
                    self.name(Source(source.id.clone()))?
                ));
            }
        }
        Ok(out)
    }
}
