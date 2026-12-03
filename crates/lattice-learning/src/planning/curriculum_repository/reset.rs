//! Resetting lesson preparation back to a clean outline state.
use super::generation_recovery::{LESSON_PREPARATION, PREPARATION_RESET};
use super::jobs::{check_program_open, validate_program_and_lessons};
use super::{curriculum_operation, validate_operation_id, LearningCurriculumRepository};
use crate::curriculum::{LearningCurriculumLessonState, LearningCurriculumRevision};
use crate::dto::LearningProgramStatus;
use crate::persistence::{decode, now};
use crate::plan_dto::{
    ResetLearningLessonPreparationRequestDto, ResetLearningLessonPreparationResultDto,
};
use crate::planning::preparation_request::PreparationRequest;
use crate::quiz_bank_jobs::QUIZ_BANK;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use lattice_core::shared::runtime::jobs::{JobRecord, JobStatus, JobStore};
use sqlx::Row;
use std::collections::HashSet;

struct ResetTarget {
    ordered_lesson_ids: Vec<String>,
    reset_set: HashSet<String>,
    lesson_json: String,
    predecessor_id: String,
    resume_lesson_id: Option<String>,
    snapshot: LearningCurriculumRevision,
    needs_revision_bump: bool,
}

impl LearningCurriculumRepository {
    /// Cancels active preparation/quiz-bank jobs, clears saved drafts,
    /// checkpoints, claims, reviews, audits, teaching findings, verifications,
    /// blocks, and reverts selected lessons back to a clean `outline` state.
    pub async fn reset_lesson_preparation(
        &self,
        request: &ResetLearningLessonPreparationRequestDto,
    ) -> Result<ResetLearningLessonPreparationResultDto> {
        validate_operation_id(&request.operation_id)?;
        let deduped = validate_program_and_lessons(&request.program_id, &request.lesson_ids)?;
        let payload = crate::persistence::hash(request)?;
        let operation = curriculum_operation(
            &request.operation_id,
            &request.program_id,
            "reset_lesson_preparation",
            &payload,
            "Operation ID was reused with different reset data.",
        );

        let mut tx = self.db.begin_write().await?;
        if let Some(replayed) = operation
            .replay::<ResetLearningLessonPreparationResultDto>(&mut tx)
            .await?
        {
            tx.commit().await?;
            return Ok(replayed);
        }

        check_program_open(&mut tx, &request.program_id, request.expected_revision).await?;
        let mut target = load_reset_target(&mut tx, &request.program_id, &deduped).await?;

        let cancelled_job_ids = reset_jobs(
            &mut tx,
            &request.program_id,
            &target.ordered_lesson_ids,
            &target.reset_set,
        )
        .await?;

        delete_lesson_preparation_artifacts(&mut tx, &request.program_id, &target.lesson_json)
            .await?;
        revert_lessons_to_outline(&mut tx, &request.program_id, &target.lesson_json).await?;

        let program_revision = if target.needs_revision_bump {
            publish_reset_revision(
                &mut tx,
                &request.program_id,
                request.expected_revision,
                &target.predecessor_id,
                target.resume_lesson_id.as_deref(),
                &mut target.snapshot,
                &target.reset_set,
            )
            .await?
        } else {
            request.expected_revision
        };

        let result = ResetLearningLessonPreparationResultDto {
            reset_lesson_ids: target.ordered_lesson_ids,
            cancelled_job_ids,
            program_revision,
        };
        operation.record(&mut tx, &result).await?;
        tx.commit().await?;
        Ok(result)
    }
}

async fn load_reset_target(
    tx: &mut WriteTx,
    program_id: &str,
    deduped: &[String],
) -> Result<ResetTarget> {
    let lesson_json = serde_json::to_string(deduped)?;
    let lesson_rows = sqlx::query(
        "SELECT l.id, l.preparation, l.curriculum_state, l.completed \
         FROM learning_lessons l \
         JOIN learning_modules m ON m.id = l.module_id \
         WHERE l.program_id = ? \
           AND l.id IN (SELECT value FROM json_each(?)) \
         ORDER BY m.ordinal, l.ordinal",
    )
    .bind(program_id)
    .bind(&lesson_json)
    .fetch_all(&mut **tx)
    .await?;
    if lesson_rows.len() != deduped.len() {
        return Err(AppError::InvalidInput(
            "Selected lessons must belong to this course.".into(),
        ));
    }

    let ordered_lesson_ids: Vec<String> = lesson_rows.iter().map(|row| row.get("id")).collect();
    let reset_set: HashSet<String> = ordered_lesson_ids.iter().cloned().collect();
    let any_lesson_was_published = lesson_rows.iter().any(|row| {
        row.get::<String, _>("preparation") != "outline"
            || row.get::<String, _>("curriculum_state") != "outline"
            || row.get::<i64, _>("completed") != 0
    });

    LearningCurriculumRepository::seed_on(tx, program_id).await?;
    let accepted_row = sqlx::query(
        "SELECT id, snapshot_json, resume_lesson_id \
         FROM learning_curriculum_revisions \
         WHERE program_id = ? AND status = 'accepted'",
    )
    .bind(program_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Accepted curriculum not found".into()))?;
    let snapshot: LearningCurriculumRevision = decode(accepted_row.get("snapshot_json"))?;
    let any_snapshot_non_outline = snapshot
        .modules
        .iter()
        .flat_map(|module| module.lessons.iter())
        .any(|lesson| {
            reset_set.contains(&lesson.id) && lesson.state != LearningCurriculumLessonState::Outline
        });

    Ok(ResetTarget {
        ordered_lesson_ids,
        reset_set,
        lesson_json,
        predecessor_id: accepted_row.get("id"),
        resume_lesson_id: accepted_row.get("resume_lesson_id"),
        snapshot,
        needs_revision_bump: any_lesson_was_published || any_snapshot_non_outline,
    })
}

async fn reset_jobs(
    tx: &mut WriteTx,
    program_id: &str,
    ordered_lesson_ids: &[String],
    reset_set: &HashSet<String>,
) -> Result<Vec<String>> {
    let mut changed = reset_preparation_jobs(tx, program_id, ordered_lesson_ids, reset_set).await?;
    let quiz_changed = cancel_lesson_quiz_bank_jobs(tx, program_id, reset_set).await?;
    changed.extend(quiz_changed);
    Ok(changed)
}

async fn reset_preparation_jobs(
    tx: &mut WriteTx,
    program_id: &str,
    ordered_lesson_ids: &[String],
    reset_set: &HashSet<String>,
) -> Result<Vec<String>> {
    let jobs = JobStore::list_for_subject_in(tx, LESSON_PREPARATION, program_id).await?;
    let mut changed_job_ids = Vec::new();
    for job in jobs {
        let Ok(parsed) = PreparationRequest::parse(&job.requested.to_string()) else {
            continue;
        };
        if !parsed.lesson_ids.iter().any(|id| reset_set.contains(id)) {
            continue;
        }
        let covers_only_reset = !parsed.lesson_ids.is_empty()
            && parsed.lesson_ids.iter().all(|id| reset_set.contains(id));
        let is_active = matches!(job.status, JobStatus::Pending | JobStatus::Running);
        if covers_only_reset || is_active {
            // Stop active multi-lesson jobs via reset_in instead of rewriting
            // checkpoints and staged drafts under a live worker.
            let was_already_reset = job.status == JobStatus::Cancelled
                && job.error_code.as_deref() == Some(PREPARATION_RESET)
                && !job.staged_result.is_some();
            JobStore::reset_in(tx, &job.id, Some(PREPARATION_RESET), "Preparation reset").await?;
            if !was_already_reset {
                changed_job_ids.push(job.id);
            }
        } else {
            let job_id = job.id.clone();
            if strip_lessons_from_multi_lesson_job(tx, job, ordered_lesson_ids, reset_set).await? {
                changed_job_ids.push(job_id);
            }
        }
    }
    Ok(changed_job_ids)
}

async fn strip_lessons_from_multi_lesson_job(
    tx: &mut WriteTx,
    job: JobRecord,
    ordered_lesson_ids: &[String],
    reset_set: &HashSet<String>,
) -> Result<bool> {
    let mut changed = false;
    for lesson_id in ordered_lesson_ids {
        let prefix = format!("{lesson_id}/");
        if JobStore::clear_checkpoints_with_prefix_in(tx, &job.id, &prefix).await? > 0 {
            changed = true;
        }
    }
    if let Some(staged) = job.staged_result.into_option() {
        let mut drafts: crate::lesson_drafts::Drafts =
            serde_json::from_value(staged).map_err(|e| AppError::Serialization(e.to_string()))?;
        let mut stripped_any = false;
        for lesson_id in reset_set {
            if drafts.drafts.remove(lesson_id).is_some() {
                stripped_any = true;
            }
        }
        if stripped_any {
            let next_staged = if drafts.drafts.is_empty() {
                None
            } else {
                Some(
                    serde_json::to_value(&drafts)
                        .map_err(|e| AppError::Serialization(e.to_string()))?,
                )
            };
            JobStore::set_staged_in(tx, &job.id, next_staged.as_ref()).await?;
            changed = true;
        }
    }
    Ok(changed)
}

async fn cancel_lesson_quiz_bank_jobs(
    tx: &mut WriteTx,
    program_id: &str,
    reset_set: &HashSet<String>,
) -> Result<Vec<String>> {
    let jobs = JobStore::list_for_subject_in(tx, QUIZ_BANK, program_id).await?;
    let mut cancelled = Vec::new();
    for job in jobs {
        if !matches!(
            job.status,
            JobStatus::Pending | JobStatus::Running | JobStatus::Interrupted
        ) {
            continue;
        }
        let Some(scope) = job.requested.get("scope") else {
            continue;
        };
        let is_lesson_scope =
            scope.get("kind").and_then(serde_json::Value::as_str) == Some("lesson");
        let lesson_id = scope.get("id").and_then(serde_json::Value::as_str);
        if is_lesson_scope && lesson_id.is_some_and(|id| reset_set.contains(id)) {
            JobStore::reset_in(tx, &job.id, Some(PREPARATION_RESET), "Preparation reset").await?;
            cancelled.push(job.id);
        }
    }
    Ok(cancelled)
}

async fn delete_lesson_preparation_artifacts(
    tx: &mut WriteTx,
    program_id: &str,
    lesson_json: &str,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM learning_lesson_claim_events \
         WHERE claim_id IN ( \
             SELECT claim_id FROM learning_lesson_claims \
             WHERE lesson_id IN (SELECT value FROM json_each(?)) \
         )",
    )
    .bind(lesson_json)
    .execute(&mut **tx)
    .await?;
    for sql in [
        "DELETE FROM learning_lesson_claims WHERE lesson_id IN (SELECT value FROM json_each(?))",
        "DELETE FROM learning_lesson_audits WHERE lesson_id IN (SELECT value FROM json_each(?))",
        "DELETE FROM learning_lesson_reviews WHERE lesson_id IN (SELECT value FROM json_each(?))",
        "DELETE FROM learning_lesson_teaching_findings WHERE lesson_id IN (SELECT value FROM json_each(?))",
        "DELETE FROM learning_lesson_verifications WHERE lesson_id IN (SELECT value FROM json_each(?))",
        "DELETE FROM learning_blocks WHERE lesson_id IN (SELECT value FROM json_each(?))",
    ] {
        sqlx::query(sql)
            .bind(lesson_json)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query(
        "DELETE FROM learning_checker_examples \
         WHERE program_id = ? AND lesson_id IN (SELECT value FROM json_each(?))",
    )
    .bind(program_id)
    .bind(lesson_json)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM learning_assessment_candidates \
         WHERE program_id = ? \
           AND lesson_id IN (SELECT value FROM json_each(?)) \
           AND NOT EXISTS ( \
               SELECT 1 FROM learning_assessment_form_items fi \
               WHERE fi.candidate_id = learning_assessment_candidates.id \
           )",
    )
    .bind(program_id)
    .bind(lesson_json)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn revert_lessons_to_outline(
    tx: &mut WriteTx,
    program_id: &str,
    lesson_json: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE learning_lessons \
         SET preparation = 'outline', curriculum_state = 'outline', completed = 0 \
         WHERE program_id = ? AND id IN (SELECT value FROM json_each(?))",
    )
    .bind(program_id)
    .bind(lesson_json)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn mark_outline(snapshot: &mut LearningCurriculumRevision, reset_set: &HashSet<String>) {
    for lesson in snapshot
        .modules
        .iter_mut()
        .flat_map(|module| module.lessons.iter_mut())
    {
        if reset_set.contains(&lesson.id) {
            lesson.state = LearningCurriculumLessonState::Outline;
            lesson.replacement_lesson_id = None;
        }
    }
}

async fn publish_reset_revision(
    tx: &mut WriteTx,
    program_id: &str,
    expected_revision: i64,
    predecessor: &str,
    resume_lesson_id: Option<&str>,
    snapshot: &mut LearningCurriculumRevision,
    reset_set: &HashSet<String>,
) -> Result<i64> {
    let changed = sqlx::query(
        "UPDATE learning_programs SET revision = revision + 1 \
         WHERE id = ? AND revision = ? AND status = ?",
    )
    .bind(program_id)
    .bind(expected_revision)
    .bind(LearningProgramStatus::Active.as_str())
    .execute(&mut **tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(AppError::Conflict(
            "Program changed before lesson preparation could reset.".into(),
        ));
    }
    mark_outline(snapshot, reset_set);
    LearningCurriculumRepository::publish_accepted(
        tx,
        program_id,
        Some(predecessor),
        snapshot,
        "Reset lesson preparation",
        resume_lesson_id,
        now(),
    )
    .await?;
    Ok(expected_revision + 1)
}
