//! The two quiz jobs on the learning job runner (sections 4.1 and 5.4):
//! `quiz_bank` writes a quiz's question bank, `quiz_grading` grades written
//! answers and short-answer near-misses, and contests' blind regrades. Both
//! are stoppable, size every model call to the window, and never time out; a
//! stopped grading job leaves its items pending, never failed. A lesson's
//! publication queues a `quiz_bank` job running [`lesson_bank_stage`].
use crate::assessment_engine::{self as engine, LearningItemFormat};
use crate::assessment_generation::{
    self as generation, AuthoredItem, AuthoringNeed, MaterialPassage, RawGrade, ShortAnswer,
    StoredItem, WrittenAnswer,
};
use crate::assessment_repository::{BankItem, ItemGrade, LearningAssessmentRepository};
use crate::bank_writing::BankWriting;
use crate::curriculum_repository::lesson_rank_in;
use crate::dto::{
    LearningAssessmentGradeStatus, LearningQuizScopeDto, LearningQuizScopeKind, LessonAnswerKey,
    LessonQuestion, LessonQuestionKind,
};
use crate::grade_rationale::{self, Checked, Grader, Reference};
use crate::lessons::trace;
use crate::persistence::now;
use crate::quiz_blueprints::{self, CourseFacts, LessonFacts};
use futures::future::BoxFuture;
use lattice_core::application::ports::llm_port::PinnedModel;
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    Backoff, JobContext, JobFailure, JobHandler, JobKindConfig, JobOutcome, JobRecord, JobStatus,
    JobStore, RecoveryPolicy,
};
use serde_json::json;
use std::sync::Arc;
use tracing::Instrument;

pub const QUIZ_BANK: &str = "learning.quiz_bank";
pub const QUIZ_GRADING: &str = "learning.quiz_grading";

/// The checkpoint a lesson's quiz job saves its stage's output under.
pub(crate) const LESSON_BANK_CHECKPOINT: &str = "lesson-bank-v1";

/// The Learning model, pinned for the whole job.
pub type ModelLoader = Arc<dyn Fn() -> BoxFuture<'static, Result<PinnedModel>> + Send + Sync>;

/// One job per course at a time for each kind; a running job resumes after a
/// restart, and a disconnected model defers it rather than failing it.
pub fn quiz_job_config() -> JobKindConfig {
    JobKindConfig::new(RecoveryPolicy::Requeue)
        .exclusive_per_subject()
        .ranked()
        .backoff(Backoff::default())
}

/// Queue writing a quiz's questions: its missing bank, or with `top_up` one
/// more form's worth.
pub async fn queue_bank(
    database: &Database,
    operation_id: &str,
    program_id: &str,
    scope: &LearningQuizScopeDto,
    top_up: bool,
) -> Result<String> {
    quiz_blueprints::validate_scope(scope)?;
    let mut tx = database.begin_write().await?;
    let needs =
        LearningAssessmentRepository::bank_needs_in(&mut tx, program_id, scope, top_up).await?;
    let rank = match (&scope.kind, &scope.id) {
        (LearningQuizScopeKind::Lesson, Some(lesson)) => lesson_rank_in(&mut tx, lesson).await?,
        _ => None,
    };
    let id = repository::queue_in(
        &mut tx,
        QUIZ_BANK,
        program_id,
        operation_id.to_string(),
        json!({"programId": program_id, "scope": scope, "topUp": top_up}),
        needs.len() as u32,
        "Waiting to write quiz questions",
        rank,
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// What writing a bank produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BankReport {
    pub written: usize,
    /// Items the checks or the blinded key review left out, with why.
    pub dropped: Vec<String>,
}

/// Typed `result_ref` payload for completed `learning.quiz_bank` jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuizBankResult(usize);

impl QuizBankResult {
    fn encode(self) -> String {
        format!("quiz_bank:{}", self.0)
    }

    fn parse(raw: Option<&str>) -> usize {
        raw.and_then(|result| result.strip_prefix("quiz_bank:"))
            .and_then(|count| count.parse().ok())
            .unwrap_or(0)
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuizBankRequest {
    program_id: String,
    scope: LearningQuizScopeDto,
    #[serde(default)]
    top_up: bool,
    #[serde(default)]
    lesson_stage: bool,
}

async fn store_authored_items(
    database: &Database,
    program_id: &str,
    items: Vec<AuthoredItem>,
    author_model: &str,
) -> Result<usize> {
    let bank_items: Vec<BankItem> = items.into_iter().map(BankItem::from).collect();
    LearningAssessmentRepository::insert_bank_items(
        database,
        program_id,
        &bank_items,
        Some(author_model),
    )
    .await
}

/// Write a quiz's missing questions with `llm` now, as the `quiz_bank` job's
/// general path does (per-format authoring, code checks, shuffled options,
/// blinded key review), without the job runner. For the course eval's live
/// hook and other callers that hold a model already.
pub async fn prepare_bank_now(
    database: &Database,
    llm: &dyn LLMPort,
    program_id: &str,
    scope: &LearningQuizScopeDto,
    top_up: bool,
) -> Result<BankReport> {
    let plan = LearningAssessmentRepository::bank_plan(database, program_id, scope, top_up).await?;
    let mut report = BankReport::default();
    let mut writing = BankWriting::with_held(plan.needs, plan.held_keys);
    while let Some(need) = writing.next() {
        let held_keys = writing.held_keys_for(&need);
        let authored =
            generation::author_items_with_keys(llm, &need, &held_keys, &plan.companies).await?;
        writing.wrote(&need, &authored);
        report.dropped.extend(authored.dropped);
        report.written +=
            store_authored_items(database, program_id, authored.items, llm.model_name()).await?;
    }
    Ok(report)
}

fn written_message(written: usize, dropped: usize) -> String {
    if dropped == 0 {
        format!("{written} questions written.")
    } else {
        format!("{written} questions written; {dropped} failed the checks and were left out.")
    }
}

/// What a finished bank job says: what it wrote, and when the quiz's first form still cannot be filled, that the
/// quiz cannot start (traced in the lesson's span for a lesson scope).
async fn completion_message(
    database: &Database,
    program_id: &str,
    scope: &LearningQuizScopeDto,
    written: usize,
    dropped: usize,
) -> Result<String> {
    let message = written_message(written, dropped);
    let Some(shortfall) =
        LearningAssessmentRepository::first_form_shortfall(database, program_id, scope).await?
    else {
        return Ok(message);
    };
    let requirement = &shortfall.requirement;
    let why = format!(
        "{} of {} {} {}-{} items for the first form",
        shortfall.eligible,
        requirement.count,
        crate::quiz_blueprints::format_name(requirement.format),
        requirement.difficulty_min,
        requirement.difficulty_max
    );
    match (&scope.kind, &scope.id) {
        (LearningQuizScopeKind::Lesson, Some(lesson_id)) => {
            trace::lesson_span(lesson_id).in_scope(|| {
                trace::decided(trace::Stage::Quiz, "quiz bank", "cannot start", &why);
            });
        }
        _ => trace::decided(trace::Stage::Quiz, "quiz bank", "cannot start", &why),
    }
    Ok(format!(
        "{message} The quiz cannot start yet: its questions could not fill a first form."
    ))
}

/// A completed lesson quiz job's numbers: what it stored, from its result,
/// and what its checks or the blinded key review left out, from its saved
/// stage output. `None` until the job has completed.
pub async fn lesson_stage_report(database: &Database, job_id: &str) -> Result<Option<BankReport>> {
    let store = JobStore::new(database.clone());
    let job = store.get(job_id).await?;
    if job.status != JobStatus::Completed {
        return Ok(None);
    }
    let written = QuizBankResult::parse(job.result_ref.as_deref());
    let dropped = match store.checkpoint(job_id, LESSON_BANK_CHECKPOINT).await? {
        Some(saved) => serde_json::from_value::<LessonBank>(saved)?.dropped,
        None => Vec::new(),
    };
    Ok(Some(BankReport { written, dropped }))
}

/// Writes a quiz's question bank.
#[derive(Clone)]
pub struct QuizBankWorker {
    pub database: Database,
    pub load_llm: ModelLoader,
    pub edits: Arc<lattice_core::shared::edits::ContentEdits>,
}

#[async_trait::async_trait]
impl JobHandler for QuizBankWorker {
    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        let _activity =
            lattice_core::shared::runtime::user_activity::UserActivity::begin("Preparing a quiz");
        let request: QuizBankRequest = serde_json::from_value(context.job().requested.clone())
            .map_err(|_| AppError::InvalidInput("The quiz job request is invalid.".into()))?;
        let plan = LearningAssessmentRepository::bank_plan(
            &self.database,
            &request.program_id,
            &request.scope,
            request.top_up,
        )
        .await?;
        if request.lesson_stage && !plan.needs.is_empty() {
            return Box::pin(self.run_lesson_stage(context, &request.program_id, &request.scope))
                .await;
        }
        if plan.needs.is_empty() {
            return Ok(JobOutcome::Completed {
                result_ref: QuizBankResult(0).encode(),
                message: "This quiz's questions are ready.".into(),
            });
        }
        let Some(pin) = context.until_cancelled((self.load_llm)()).await else {
            return Ok(JobOutcome::Stopped);
        };
        let pin = pin?;
        let llm = pin.llm.as_ref();
        let total = context.job().progress_total;
        let planned = plan.needs.len();
        let mut written = 0usize;
        let mut dropped = 0usize;
        let mut taken = 0usize;
        let mut writing = BankWriting::with_held(plan.needs, plan.held_keys);
        while let Some(need) = writing.next() {
            context
                .progress(
                    (taken as u32).min(total),
                    &format!("Writing quiz questions ({} of {planned})", taken + 1),
                    None,
                )
                .await?;
            taken += 1;
            let held_keys = writing.held_keys_for(&need);
            let Some(authored) = context
                .until_cancelled(Box::pin(generation::author_items_with_keys(
                    llm,
                    &need,
                    &held_keys,
                    &plan.companies,
                )))
                .await
            else {
                return Ok(JobOutcome::Stopped);
            };
            let authored = authored?;
            writing.wrote(&need, &authored);
            dropped += authored.dropped.len();
            written += store_authored_items(
                &self.database,
                &request.program_id,
                authored.items,
                llm.model_name(),
            )
            .await?;
        }
        Ok(JobOutcome::Completed {
            result_ref: QuizBankResult(written).encode(),
            message: completion_message(
                &self.database,
                &request.program_id,
                &request.scope,
                written,
                dropped,
            )
            .await?,
        })
    }

    fn failure(&self, job: &JobRecord, error: &AppError) -> JobFailure {
        crate::curriculum_repository::lesson_failure(job, error)
    }
}

impl QuizBankWorker {
    async fn author_and_checkpoint_lesson_bank(
        &self,
        context: &JobContext,
        program_id: &str,
        lesson_id: &str,
        pinned: &mut Option<PinnedModel>,
    ) -> Result<Option<LessonBank>> {
        let inputs =
            repository::lesson_inputs(&self.database, &self.edits, program_id, lesson_id).await?;
        let pin = match pinned.as_ref() {
            Some(pin) => pin,
            None => {
                let Some(loaded) = context.until_cancelled((self.load_llm)()).await else {
                    return Ok(None);
                };
                pinned.insert(loaded?)
            }
        };
        let Some(bank) = context
            .until_cancelled(
                Box::pin(lesson_bank_stage(
                    pin.llm.as_ref(),
                    &self.database,
                    LessonBankRequest {
                        program_id,
                        lesson_id,
                        title: &inputs.title,
                        objective: &inputs.objective,
                        material: inputs.material,
                        seeds: inputs.seeds,
                    },
                ))
                .instrument(trace::lesson_span(lesson_id)),
            )
            .await
        else {
            return Ok(None);
        };
        let mut bank = bank?;
        bank.marks = inputs.marks;
        context
            .put_checkpoint(LESSON_BANK_CHECKPOINT, &serde_json::to_value(&bank)?)
            .await?;
        Ok(Some(bank))
    }

    /// A published lesson's bank: its stage runs on the lesson's own rows,
    /// saves its output under a checkpoint, and repeats if an edit landed
    /// while authoring ran.
    async fn run_lesson_stage(
        &self,
        context: &JobContext,
        program_id: &str,
        scope: &LearningQuizScopeDto,
    ) -> Result<JobOutcome> {
        let lesson_id = scope
            .id
            .as_deref()
            .ok_or_else(|| AppError::InvalidInput("The quiz job names no lesson.".into()))?;
        context
            .progress(0, "Writing this lesson's quiz questions", None)
            .await?;
        let mut saved: Option<LessonBank> = context
            .checkpoint(LESSON_BANK_CHECKPOINT)
            .await?
            .and_then(|value| serde_json::from_value(value).ok());
        let mut pinned: Option<PinnedModel> = None;
        loop {
            let bank = match saved.take() {
                Some(bank) => bank,
                None => {
                    let Some(bank) = self
                        .author_and_checkpoint_lesson_bank(
                            context,
                            program_id,
                            lesson_id,
                            &mut pinned,
                        )
                        .await?
                    else {
                        return Ok(JobOutcome::Stopped);
                    };
                    bank
                }
            };
            let items: Vec<BankItem> = bank
                .items
                .iter()
                .map(|authored| {
                    let mut bank_item = BankItem::from(authored.clone());
                    bank_item.item.outcome_ids = vec![bank.outcome_id.clone()];
                    bank_item.lesson_id = Some(lesson_id.to_owned());
                    bank_item
                })
                .collect();
            match repository::publish_lesson_bank(
                &self.database,
                &self.edits,
                program_id,
                &bank.marks,
                &items,
                bank.author_model.as_deref(),
            )
            .await?
            {
                repository::Published::Moved => {
                    context
                        .put_checkpoint(LESSON_BANK_CHECKPOINT, &serde_json::Value::Null)
                        .await?;
                }
                repository::Published::Written(written) => {
                    let dropped = bank.dropped.len();
                    trace_lesson_bank(lesson_id, &bank, written);
                    return Ok(JobOutcome::Completed {
                        result_ref: QuizBankResult(written).encode(),
                        message: completion_message(
                            &self.database,
                            program_id,
                            scope,
                            written,
                            dropped,
                        )
                        .await?,
                    });
                }
            }
        }
    }
}

fn trace_lesson_bank(lesson_id: &str, bank: &LessonBank, written: usize) {
    let dropped = bank.dropped.len();
    trace::lesson_span(lesson_id).in_scope(|| {
        for authored in &bank.items {
            trace::decided(
                trace::Stage::Quiz,
                &format!("question {}", authored.candidate.prompt),
                "kept",
                "written for the quiz bank and reviewed",
            );
        }
        for reason in &bank.dropped {
            trace::decided(trace::Stage::Quiz, "quiz item", "dropped", reason);
        }
        trace::decided(
            trace::Stage::Quiz,
            "quiz bank",
            "written",
            &format!("{written} items inserted, {dropped} dropped"),
        );
    });
}

mod grading;
mod lesson_stage;
mod repository;

pub(crate) use repository::{queue_grading_in, queue_lesson_bank_in};

pub use grading::{grade_written_answer, judge_short_answer, QuizGradingWorker};
#[cfg(test)]
pub(crate) use lesson_stage::lesson_seed_items;
pub(crate) use lesson_stage::{
    lesson_bank_stage, lesson_question_item, lesson_seed_items_verified, LessonBank,
    LessonBankRequest,
};
