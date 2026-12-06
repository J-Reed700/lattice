//! The course a tutor chat is bound to, opened for one turn.

use super::binding::CourseRole;
use super::facts::replies_since_check;
use super::prompt::{self, TurnFacts};
use super::repository::conversation_course;
use super::tools;
use crate::dto::{LearningLessonDto, LearningModuleDto, LearningPreparation, LearningProgramDto};
use crate::lessons::ready_lesson::{find_lesson, lesson_in};
use crate::references::course_index::CourseIndexes;
use crate::repository::LearningRepository;
use async_trait::async_trait;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::turn_source::{
    SourcePassage, TurnSourcePolicy, TurnSourcePort,
};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::OnceCell;
use tracing::warn;

/// The due cards a turn's facts show; `due_reviews` lists the rest. A card
/// asked on one turn is rated on the next, when the tool result that gave its
/// name is gone, and a session works through them one at a time.
const CARDS_SHOWN: usize = 5;

/// Called after the tutor writes to a note, so the vault's mirror picks it up.
pub type NoteWritten = Arc<dyn Fn() + Send + Sync>;

pub struct CourseTurn {
    pub(super) database: Database,
    pub(super) courses: Option<Arc<CourseIndexes>>,
    pub(super) conversation_id: String,
    pub(super) program_id: String,
    pub(super) lesson_id: Option<String>,
    pub(super) role: CourseRole,
    pub(super) note_written: NoteWritten,
    pub(super) names: Arc<TurnNames>,
    program: OnceCell<LearningProgramDto>,
}

impl std::fmt::Debug for CourseTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CourseTurn")
            .field("conversation_id", &self.conversation_id)
            .field("program_id", &self.program_id)
            .field("lesson_id", &self.lesson_id)
            .field("role", &self.role)
            .finish()
    }
}

impl CourseTurn {
    /// `None` for a chat bound to no course. A binding that cannot be read is an
    /// error: the turn fails rather than running as a plain chat.
    pub async fn resolve(
        database: &Database,
        courses: Option<Arc<CourseIndexes>>,
        conversation_id: &str,
        note_written: NoteWritten,
        names: Arc<TurnNames>,
    ) -> Result<Option<Self>> {
        let Some(binding) = conversation_course(database, conversation_id).await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            database: database.clone(),
            courses,
            conversation_id: conversation_id.to_string(),
            program_id: binding.program_id,
            lesson_id: binding.lesson_id,
            role: binding.role,
            note_written,
            names,
            program: OnceCell::new(),
        }))
    }

    /// The course, read once a turn.
    pub(super) async fn program(&self) -> Result<&LearningProgramDto> {
        self.program
            .get_or_try_init(|| async {
                LearningRepository::new(self.database.clone())
                    .get(&self.program_id)
                    .await
            })
            .await
    }

    /// The lesson this turn is about: the one the chat was opened from while the
    /// course still has it, else the learner's current one, else the first not
    /// finished.
    fn working_lesson_of<'p>(
        &self,
        program: &'p LearningProgramDto,
    ) -> Option<(&'p LearningModuleDto, &'p LearningLessonDto)> {
        self.opened_from(program)
            .or_else(|| current_lesson(program))
    }

    /// The lesson a tool call means: the one it named, else the lesson this
    /// turn is about. `doing` completes the refusal when the course has no
    /// lesson: "This course has no lesson to {doing}."
    pub(super) fn lesson_meant<'p>(
        &self,
        program: &'p LearningProgramDto,
        named: Option<&str>,
        doing: &str,
    ) -> Result<(&'p LearningModuleDto, &'p LearningLessonDto)> {
        match named {
            Some(id) => find_lesson(program, id),
            None => self.working_lesson_of(program).ok_or_else(|| {
                AppError::InvalidInput(format!("This course has no lesson to {doing}."))
            }),
        }
    }

    /// The lesson the chat was opened from, when the course still has it.
    pub(super) fn opened_from<'p>(
        &self,
        program: &'p LearningProgramDto,
    ) -> Option<(&'p LearningModuleDto, &'p LearningLessonDto)> {
        let id = self.lesson_id.as_deref()?;
        lesson_in(program, id)
    }

    async fn facts(&self) -> TurnFacts {
        let program = match self.program().await {
            Ok(program) => program,
            Err(error) => {
                warn!(%error, "Could not read the tutor's course");
                return TurnFacts::default();
            }
        };
        let lessons = || program.modules.iter().flat_map(|module| &module.lessons);
        let due = self
            .due_cards()
            .await
            .inspect_err(|error| warn!(%error, "Could not read the course's due cards"))
            .ok();
        let replies_since_check = replies_since_check(&self.database, &self.conversation_id)
            .await
            .inspect_err(|error| warn!(%error, "Could not read the tutor's last check"))
            .ok();
        let sections = self
            .working_lesson_of(program)
            .filter(|(_, lesson)| lesson.preparation == LearningPreparation::Ready)
            .map(|(module, lesson)| {
                let named = lesson
                    .blocks
                    .iter()
                    .zip(0u32..)
                    .filter_map(|(block, index)| {
                        self.named_section(&lesson.id, index, &block.title)
                            .inspect_err(|error| warn!(%error, "Could not name a lesson section"))
                            .ok()
                    })
                    .collect::<Vec<_>>();
                (place(&module.title, &lesson.title), named)
            })
            .filter(|(_, named)| !named.is_empty());
        TurnFacts {
            title: program.summary.title.clone(),
            goal: program.summary.goal.clone(),
            lessons_finished: lessons().filter(|lesson| lesson.completed).count(),
            lessons: lessons().count(),
            current_lesson: current_lesson(program)
                .map(|(module, lesson)| place(&module.title, &lesson.title)),
            focus: self.opened_from(program).map(|(module, lesson)| {
                (
                    place(&module.title, &lesson.title),
                    lesson.objective.clone(),
                )
            }),
            sections,
            cards_due: due.as_ref().map(|cards| cards.len() as i64),
            next_cards: due
                .iter()
                .flatten()
                .take(CARDS_SHOWN)
                .filter_map(|card| {
                    self.card_entry(&card.id, &card.front, &card.options)
                        .inspect_err(|error| warn!(%error, "Could not name a due card"))
                        .ok()
                })
                .collect(),
            replies_since_check,
        }
    }
}

/// Where a lesson sits in its course, as a passage's label names it.
pub(super) fn place(module_title: &str, lesson_title: &str) -> String {
    format!("{module_title} › {lesson_title}")
}

fn current_lesson(
    program: &LearningProgramDto,
) -> Option<(&LearningModuleDto, &LearningLessonDto)> {
    let lessons = || {
        program
            .modules
            .iter()
            .flat_map(|module| module.lessons.iter().map(move |lesson| (module, lesson)))
    };
    let current = program.summary.current_lesson_id.as_deref();
    lessons()
        .find(|(_, lesson)| Some(lesson.id.as_str()) == current)
        .or_else(|| lessons().find(|(_, lesson)| !lesson.completed))
}

#[async_trait]
impl TurnSourcePort for CourseTurn {
    fn policy(&self) -> TurnSourcePolicy {
        prompt::policy(self.role)
    }

    fn owns_tool(&self, tool: &str) -> bool {
        tools::is_course_tool(tool)
    }

    fn reads_only(&self, tool: &str) -> bool {
        tools::only_reads(tool)
    }

    fn activity_label(&self, tool: &str, arguments: &Value) -> String {
        tools::activity_label(tool, arguments)
    }

    fn add_tools(&self, turn_tools: &mut Vec<ToolDefinition>) {
        for definition in tools::definitions() {
            if !turn_tools.iter().any(|tool| tool.name == definition.name) {
                turn_tools.push(definition);
            }
        }
    }

    async fn context_block(
        &self,
        max_chars: usize,
        tools_offered: bool,
        _question: Option<&str>,
    ) -> Result<String> {
        let block = prompt::render_context(&self.facts().await, tools_offered, max_chars);
        self.keep_names().await?;
        Ok(block)
    }

    async fn passages(&self, question: &str, max_chars: usize) -> Result<Vec<SourcePassage>> {
        let passages = self
            .first_passages(question, max_chars)
            .await
            .unwrap_or_else(|error| {
                warn!(%error, "Course search failed; the turn runs without passages");
                Vec::new()
            });
        self.keep_names().await?;
        Ok(passages)
    }

    async fn execute_tool(&self, call: FunctionCall, max_chars: usize) -> Result<FunctionResult> {
        let result = self.run_tool(call, max_chars).await;
        self.keep_names().await?;
        Ok(result)
    }
}
