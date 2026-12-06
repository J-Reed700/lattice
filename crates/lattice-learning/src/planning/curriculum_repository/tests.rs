//! Tests for plan revisions, diagnostics and lesson jobs.
use super::preparation::lesson_checkpoint_key;
use super::*;
use crate::{
    curriculum::{
        LearningCurriculumLesson, LearningCurriculumLessonState, LearningCurriculumOperation,
        LearningGenerationJobKind, LearningGenerationJobStatus, LearningJobEndReason,
    },
    dto::{AcceptLearningProgramRequestDto, LearningProgramDto},
    repository::LearningRepository,
    tests::{fixture, pool},
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobStatus, RecoveryPolicy};
use sqlx::SqlitePool;

async fn active_program(database: &Database) -> Result<LearningProgramDto> {
    let repo = LearningRepository::new(database.clone());
    let program = fixture();
    repo.create(&program).await?;
    repo.accept(&AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await?;
    repo.get(&program.summary.id).await
}

fn op_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn jobs(database: &Database) -> JobStore {
    JobStore::new(database.clone())
}

fn new_lesson() -> LearningCurriculumLesson {
    LearningCurriculumLesson {
        id: uuid::Uuid::new_v4().to_string(),
        title: "A new neutral lesson".into(),
        objective: "Explain one relevant idea".into(),
        estimated_minutes: 20,
        state: LearningCurriculumLessonState::Outline,
        assessment_started: false,
        replacement_lesson_id: None,
    }
}

#[tokio::test]
async fn real_migration_seeds_uuid_outcomes_and_preview_is_replayable_and_cas_guarded() -> Result<()>
{
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let plan = repo.plan(&program.summary.id).await?;
    let accepted = plan.accepted_revision.expect("seed snapshot");
    let outcome_id = accepted.modules[0].outcome_ids[0].clone();
    assert!(uuid::Uuid::parse_str(&outcome_id).is_ok());
    let exists: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM learning_outcome_definitions WHERE id=? AND program_id=?",
    )
    .bind(&outcome_id)
    .bind(&program.summary.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(exists, 1);

    let added = new_lesson();
    let request = PreviewLearningCurriculumRevisionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        reason: "Adjust upcoming practice".into(),
        operations: vec![LearningCurriculumOperation::AddLesson {
            module_id: accepted.modules[0].id.clone(),
            after_lesson_id: None,
            lesson: added.clone(),
        }],
    };
    let preview = repo.preview(&request).await?;
    let draft = preview.draft_revision.expect("draft snapshot");
    assert_eq!(
        preview.required_lesson_count_after,
        preview.required_lesson_count_before + 1
    );
    assert!(draft.modules[0]
        .lessons
        .iter()
        .any(|lesson| lesson.id == added.id));
    let replay = repo.preview(&request).await?;
    assert_eq!(replay.draft_revision.unwrap().id, draft.id);

    let mut changed_payload = request.clone();
    changed_payload.reason.push_str(" changed");
    assert!(repo.preview(&changed_payload).await.is_err());
    let mut stale = request;
    stale.operation_id = op_id();
    stale.expected_revision -= 1;
    crate::tests::assert_conflict(repo.preview(&stale).await);

    let accept = LearningCurriculumRevisionActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        revision_id: draft.id.clone(),
        expected_revision: program.summary.revision,
    };
    let accepted_plan = repo.accept_revision(&accept).await?;
    assert_eq!(accepted_plan.accepted_revision.unwrap().id, draft.id);
    crate::tests::assert_conflict(
        repo.accept_revision(&LearningCurriculumRevisionActionRequestDto {
            operation_id: op_id(),
            ..accept.clone()
        })
        .await,
    );
    let revision_after_accept: i64 =
        sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&program.summary.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(revision_after_accept, program.summary.revision + 1);
    assert_eq!(
        repo.accept_revision(&accept)
            .await?
            .accepted_revision
            .unwrap()
            .id,
        draft.id
    );
    let revision_after_replay: i64 =
        sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&program.summary.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(revision_after_replay, revision_after_accept);
    let stored_snapshot: String =
        sqlx::query_scalar("SELECT snapshot_json FROM learning_curriculum_revisions WHERE id=?")
            .bind(&draft.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        serde_json::from_str::<LearningCurriculumRevision>(&stored_snapshot)
            .map_err(|e| AppError::Serialization(e.to_string()))?,
        draft
    );
    let accepted_at: Option<i64> =
        sqlx::query_scalar("SELECT accepted_at FROM learning_curriculum_revisions WHERE id=?")
            .bind(&draft.id)
            .fetch_one(&pool)
            .await?;
    assert!(
        accepted_at.is_some(),
        "acceptance time survives revision history changes"
    );
    Ok(())
}

#[tokio::test]
async fn diagnostic_lifecycle_is_idempotent_complete_and_does_not_claim_mastery() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let start = StartLearningDiagnosticRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
    };
    let active = repo.start_diagnostic(&start).await?;
    assert_eq!(active.status, LearningDiagnosticStatus::Active);
    assert!(active
        .prompts
        .iter()
        .all(|prompt| prompt.prompt.starts_with("Self-inventory:")));
    for prompt in &active.prompts {
        let durable: i64 = sqlx::query_scalar("SELECT count(*) FROM learning_outcome_definitions WHERE program_id=? AND id=? AND title=?")
            .bind(&program.summary.id).bind(&prompt.outcome_id).bind(&prompt.outcome_title)
            .fetch_one(&pool).await?;
        assert_eq!(
            durable, 1,
            "diagnostic outcome ID and title must come from saved definitions"
        );
    }
    assert_eq!(repo.start_diagnostic(&start).await?.id, active.id);
    let mut changed_start = start.clone();
    changed_start.expected_revision += 1;
    assert!(repo.start_diagnostic(&changed_start).await.is_err());

    let mut incomplete = SubmitLearningDiagnosticRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        diagnostic_id: active.id.clone(),
        expected_revision: program.summary.revision,
        responses: vec![],
        save_only: false,
        expected_diagnostic_revision: None,
    };
    assert!(repo.submit_diagnostic(&incomplete).await.is_err());
    incomplete.responses = active
        .prompts
        .iter()
        .map(|prompt| LearningDiagnosticResponseDto {
            prompt_id: prompt.id.clone(),
            response: "I have some familiarity and a question to explore.".into(),
        })
        .collect();
    let submitted = repo.submit_diagnostic(&incomplete).await?;
    assert_eq!(submitted.status, LearningDiagnosticStatus::Submitted);
    assert_eq!(submitted.source_coverage_gaps.len(), active.prompts.len());
    assert!(submitted
        .interpretation
        .contains("do not establish mastery"));
    assert_eq!(repo.submit_diagnostic(&incomplete).await?.id, active.id);
    let mut changed_answer = incomplete.clone();
    changed_answer.responses[0].response.push_str(" changed");
    assert!(repo.submit_diagnostic(&changed_answer).await.is_err());

    let skipped = repo
        .skip_diagnostic(&SkipLearningDiagnosticRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(skipped.status, LearningDiagnosticStatus::Skipped);
    Ok(())
}

#[tokio::test]
async fn a_course_that_changed_since_it_was_loaded_is_reported_as_a_conflict() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let stale = program.summary.revision + 1;
    crate::tests::assert_conflict(
        repo.discard_revision(&DiscardLearningCurriculumRevisionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            revision_id: op_id(),
            expected_revision: stale,
        })
        .await,
    );
    let target = program.modules[1].lessons[1].id.clone();
    crate::tests::assert_conflict(
        repo.start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: stale,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[target]}).to_string(),
            progress_total: 1,
        })
        .await,
    );
    crate::tests::assert_conflict(
        repo.cancel_job(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: op_id(),
            expected_revision: stale,
        })
        .await,
    );
    Ok(())
}

#[tokio::test]
async fn a_starting_point_that_changed_since_it_was_loaded_is_reported_as_a_conflict() -> Result<()>
{
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let stale = program.summary.revision + 1;
    crate::tests::assert_conflict(
        repo.start_diagnostic(&StartLearningDiagnosticRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: stale,
        })
        .await,
    );
    crate::tests::assert_conflict(
        repo.skip_diagnostic(&SkipLearningDiagnosticRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: stale,
        })
        .await,
    );
    let active = repo
        .start_diagnostic(&StartLearningDiagnosticRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    let submit = |expected_revision: i64, expected_diagnostic_revision: Option<i64>| {
        SubmitLearningDiagnosticRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            diagnostic_id: active.id.clone(),
            expected_revision,
            responses: vec![],
            save_only: true,
            expected_diagnostic_revision,
        }
    };
    crate::tests::assert_conflict(repo.submit_diagnostic(&submit(stale, None)).await);
    crate::tests::assert_conflict(
        repo.submit_diagnostic(&submit(program.summary.revision, Some(99)))
            .await,
    );
    Ok(())
}

#[tokio::test]
async fn completed_and_assessed_lessons_are_protected_by_current_outcome_joins() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let accepted = repo
        .plan(&program.summary.id)
        .await?
        .accepted_revision
        .expect("accepted snapshot");
    let completed_lesson = accepted.modules[1].lessons[0].id.clone();
    sqlx::query("UPDATE learning_lessons SET completed=1 WHERE id=?")
        .bind(&completed_lesson)
        .execute(&pool)
        .await?;

    let module = &accepted.modules[0];
    let assessed_lesson = module.lessons[0].id.clone();
    let outcome_id = module.outcome_ids[0].clone();
    let blueprint_id = uuid::Uuid::new_v4().to_string();
    let candidate_id = uuid::Uuid::new_v4().to_string();
    let form_id = uuid::Uuid::new_v4().to_string();
    let stamp = now();
    sqlx::query("INSERT INTO learning_assessment_blueprints(id,program_id,revision,predecessor_revision,purpose,title,instructions,expected_minutes,allowed_aids_json,passing_score,rubric_json,feedback_timing,source_version_ids_json,status,change_reason,created_at) VALUES(?,?,1,NULL,'practice','A neutral assessment','Respond to the prompts.',20,'[]',0.6,'[]','immediate','[]','accepted','Initial',?)")
        .bind(&blueprint_id).bind(&program.summary.id).bind(stamp).execute(&pool).await?;
    sqlx::query("INSERT INTO learning_assessment_candidates(id,program_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,source_version_ids_json,authored_by,author_model,content_sha256,created_at) VALUES(?,?,?,'single_choice',1,'A neutral prompt','[\"A\",\"B\"]',NULL,'[]','[]','person',NULL,?,?)")
        .bind(&candidate_id).bind(&program.summary.id).bind(&outcome_id).bind(uuid::Uuid::new_v4().to_string()).bind(stamp).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO learning_assessment_candidate_outcomes(candidate_id,outcome_id) VALUES(?,?)",
    )
    .bind(&candidate_id)
    .bind(&outcome_id)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO learning_assessment_forms(id,program_id,blueprint_id,blueprint_revision,retake_of_form_id,status,revision,title,instructions,expected_minutes,allowed_aids_json,purpose,passing_score,rubric_json,feedback_timing,source_version_ids_json,model_name,created_at,updated_at,submitted_at) VALUES(?,?,?,1,NULL,'active',0,'A neutral form','Respond to the prompts.',20,'[]','practice',0.6,'[]','immediate','[]',NULL,?,?,NULL)")
        .bind(&form_id).bind(&program.summary.id).bind(&blueprint_id).bind(stamp).bind(stamp).execute(&pool).await?;
    sqlx::query("INSERT INTO learning_assessment_form_items(form_id,ordinal,candidate_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,points,previously_exposed) VALUES(?,0,?,?,'single_choice',1,'A neutral prompt','[\"A\",\"B\"]',NULL,'[]',1,0)")
        .bind(&form_id).bind(&candidate_id).bind(&outcome_id).execute(&pool).await?;
    sqlx::query("INSERT INTO learning_assessment_form_item_outcomes(form_id,item_ordinal,outcome_id) VALUES(?,0,?)")
        .bind(&form_id).bind(&outcome_id).execute(&pool).await?;

    let plan = repo.plan(&program.summary.id).await?;
    assert!(plan.protected_lesson_ids.contains(&completed_lesson));
    assert!(plan.protected_lesson_ids.contains(&assessed_lesson));

    let rejected_completed = repo
        .preview(&PreviewLearningCurriculumRevisionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            reason: "Try changing completed work".into(),
            operations: vec![LearningCurriculumOperation::SkipLesson {
                lesson_id: completed_lesson,
            }],
        })
        .await;
    assert!(rejected_completed.is_err());
    let rejected_assessed = repo
        .preview(&PreviewLearningCurriculumRevisionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            reason: "Try changing assessed module work".into(),
            operations: vec![LearningCurriculumOperation::SkipLesson {
                lesson_id: assessed_lesson,
            }],
        })
        .await;
    assert!(rejected_assessed.is_err());
    Ok(())
}

#[tokio::test]
async fn the_plan_reports_a_lesson_completed_since_the_snapshot_as_protected_and_preview_agrees(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let accepted = repo
        .plan(&program.summary.id)
        .await?
        .accepted_revision
        .expect("accepted snapshot");
    let completed_lesson = accepted.modules[1].lessons[0].id.clone();
    let open_lesson = accepted.modules[1].lessons[1].id.clone();
    sqlx::query("UPDATE learning_lessons SET completed=1 WHERE id=?")
        .bind(&completed_lesson)
        .execute(&pool)
        .await?;

    let plan = repo.plan(&program.summary.id).await?;
    assert_eq!(
        plan.protected_lesson_ids,
        std::slice::from_ref(&completed_lesson)
    );
    let skip = |lesson_id: String| PreviewLearningCurriculumRevisionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        reason: "Shorten the course".into(),
        operations: vec![LearningCurriculumOperation::SkipLesson { lesson_id }],
    };
    assert!(repo.preview(&skip(completed_lesson)).await.is_err());
    assert!(repo
        .preview(&skip(open_lesson))
        .await?
        .draft_revision
        .is_some());
    Ok(())
}

#[tokio::test]
async fn a_snapshot_lesson_with_no_row_is_a_broken_invariant_not_a_skip() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let mut snapshot = repo
        .plan(&program.summary.id)
        .await?
        .accepted_revision
        .expect("accepted snapshot");
    snapshot.modules[0].lessons[0].id = uuid::Uuid::new_v4().to_string();

    let mut read = database.begin_read().await?;
    let brought = LearningCurriculumRepository::bring_up_to_progress(
        &mut read,
        &program.summary.id,
        &mut snapshot,
    )
    .await;
    assert!(brought.is_err());
    Ok(())
}

#[tokio::test]
async fn selected_lesson_jobs_allow_placement_and_retry_failures_without_duplicate_workers(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let target = program.modules[1].lessons[1].id.clone();
    let request = StartLearningGenerationJobRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        kind: LearningGenerationJobKind::LessonPreparation,
        request_json: serde_json::json!({"lessonIds":[target]}).to_string(),
        progress_total: 1,
    };
    let first = repo.start_lesson_job(&request).await?;
    assert_eq!(repo.start_lesson_job(&request).await?.id, first.id);
    assert!(jobs(&database).claim(&first.id).await?.is_some());
    jobs(&database)
        .fail(&first.id, "generation_failed", "Synthetic review failure")
        .await?;
    let (left, right) = tokio::join!(
        repo.start_lesson_job(&request),
        repo.start_lesson_job(&request)
    );
    let retry = left?;
    assert_eq!(retry.id, right?.id);
    assert_ne!(retry.id, first.id);
    assert_eq!(retry.retry_of_job_id.as_deref(), Some(first.id.as_str()));
    assert!(jobs(&database).claim(&retry.id).await?.is_some());
    assert!(jobs(&database).claim(&retry.id).await?.is_none());
    jobs(&database)
        .fail(&retry.id, "generation_failed", "A second synthetic failure")
        .await?;
    let next = repo.start_lesson_job(&request).await?;
    assert_eq!(next.retry_of_job_id.as_deref(), Some(retry.id.as_str()));
    assert_eq!(repo.start_lesson_job(&request).await?.id, next.id);
    let mut invalid = request.clone();
    invalid.operation_id = op_id();
    invalid.request_json = serde_json::json!({"lessonIds":[op_id()]}).to_string();
    assert!(repo.start_lesson_job(&invalid).await.is_err());
    let mut batch = request;
    batch.operation_id = op_id();
    batch.progress_total = 2;
    batch.request_json=serde_json::json!({"lessonIds":[program.modules[1].lessons[1].id,program.modules[0].lessons[0].id]}).to_string();
    assert!(repo.start_job(&batch).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_job_an_update_ended_says_so_and_another_does_not() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let start = |lesson: &str| StartLearningGenerationJobRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        kind: LearningGenerationJobKind::LessonPreparation,
        request_json: serde_json::json!({"lessonIds":[lesson]}).to_string(),
        progress_total: 1,
    };
    let ended = repo
        .start_lesson_job(&start(&program.modules[1].lessons[1].id))
        .await?;
    assert!(jobs(&database).claim(&ended.id).await?.is_some());
    jobs(&database)
        .fail(&ended.id, "generation_failed", "Synthetic failure")
        .await?;
    let mut tx = database.begin_write().await?;
    JobStore::reset_in(
        &mut tx,
        &ended.id,
        Some("ended_by_update"),
        "Ended by update",
    )
    .await?;
    tx.commit().await?;
    let other = repo
        .start_lesson_job(&start(&program.modules[0].lessons[0].id))
        .await?;
    assert!(jobs(&database).claim(&other.id).await?.is_some());
    jobs(&database)
        .fail(&other.id, "generation_failed", "Another synthetic failure")
        .await?;

    let listed = repo.jobs(&program.summary.id).await?;
    let flag = |id: &str| {
        let job = listed.iter().find(|job| job.id == id).unwrap();
        serde_json::to_value(job).unwrap()["endedBy"].clone()
    };
    assert_eq!(flag(&ended.id), serde_json::json!("update"));
    assert_eq!(flag(&other.id), serde_json::Value::Null);
    Ok(())
}

#[tokio::test]
async fn deleting_a_program_removes_its_jobs_and_their_saved_work() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let other = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let start = |program: &LearningProgramDto| StartLearningGenerationJobRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        kind: LearningGenerationJobKind::LessonPreparation,
        request_json: serde_json::json!({"lessonIds":[program.modules[0].lessons[0].id]})
            .to_string(),
        progress_total: 1,
    };
    let job = repo.start_job(&start(&program)).await?;
    let kept = repo.start_job(&start(&other)).await?;
    assert!(jobs(&database).claim(&job.id).await?.is_some());
    let lesson = &program.modules[0].lessons[0].id;
    repo.save_lesson_checkpoint(&job.id, lesson, "step", serde_json::json!(1))
        .await?;
    jobs(&database)
        .fail(&job.id, "generation_failed", "Fixture failure")
        .await?;
    let retry = repo
        .retry_job(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: job.id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;

    LearningRepository::new(database.clone())
        .delete(&program.summary.id)
        .await?;
    for id in [&job.id, &retry.id] {
        assert!(matches!(
            jobs(&database).get(id).await,
            Err(AppError::NotFound(_))
        ));
        assert!(jobs(&database)
            .checkpoint(id, &lesson_checkpoint_key(lesson, "step"))
            .await?
            .is_none());
    }
    assert!(repo.jobs(&program.summary.id).await?.is_empty());
    assert_eq!(
        repo.job(&kept.id).await?.status,
        LearningGenerationJobStatus::Pending
    );
    Ok(())
}

#[tokio::test]
async fn job_restart_recovery_retry_and_publication_are_durable_and_atomic() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let curriculum = LearningCurriculumRepository::new(database.clone());
    let stored = curriculum.plan(&program.summary.id).await?;
    let accepted = stored.accepted_revision.expect("accepted");
    let target = accepted.modules[0].lessons[0].id.clone();
    // Establish the conflicting persisted item before the job's content
    // baseline: another course's bank item already holds the ID the staged
    // lesson's question joins the bank under. This test exercises
    // publication rollback, not a stale job.
    let duplicate_question_id = uuid::Uuid::new_v4().to_string();
    let other = active_program(&database).await?;
    let other_outcome = curriculum
        .plan(&other.summary.id)
        .await?
        .accepted_revision
        .expect("accepted")
        .modules[0]
        .outcome_ids[0]
        .clone();
    sqlx::query("INSERT INTO learning_assessment_candidates(id,program_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,source_version_ids_json,authored_by,author_model,content_sha256,created_at) VALUES(?,?,?,'single_choice',2,'Existing item','[\"One\",\"Two\"]',NULL,'[]','[]','person',NULL,?,?)")
        .bind(&duplicate_question_id).bind(&other.summary.id).bind(&other_outcome).bind(uuid::Uuid::new_v4().to_string()).bind(now()).execute(&pool).await?;
    let request = StartLearningGenerationJobRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        expected_revision: program.summary.revision,
        kind: LearningGenerationJobKind::LessonPreparation,
        request_json: serde_json::json!({"lessonIds":[target]}).to_string(),
        progress_total: 1,
    };
    let job = curriculum.start_job(&request).await?;
    assert_eq!(curriculum.start_job(&request).await?.id, job.id);
    let mut mismatch = request.clone();
    mismatch.request_json = "{\"lessonIds\":[]}".into();
    assert!(curriculum.start_job(&mismatch).await.is_err());
    assert!(jobs(&database).claim(&job.id).await?.is_some());
    let draft_body = "{\"blocks\":[{\"body\":\"Unpublished lesson draft\"}]}";
    crate::lesson_drafts::run(&database, &curriculum, &job.id, &target, async {
        crate::lesson_drafts::keep_authoring(
            "same-lesson-request",
            &crate::lesson_drafts::AuthoringContext {
                input_hash: "matching-inputs".into(),
                prompt: "Original authoring prompt and citation order".into(),
                sources: program.sources.clone(),
                reference_hashes: crate::teaching::versions(&program.sources),
            },
        )
        .await?;
        assert!(crate::lesson_drafts::resume("matching-inputs".into())
            .await?
            .is_none());
        crate::lesson_drafts::save(draft_body).await?;
        crate::lesson_drafts::record_teaching(draft_body, "teaching-policy".into()).await?;
        crate::lesson_drafts::record_claim_inventory(draft_body, "audited-inventory".into())
            .await?;
        crate::lesson_drafts::record_pending_repair(draft_body, "failed-checks-to-repair".into())
            .await?;
        crate::lesson_drafts::record_pending_repair(draft_body, "failed-checks-to-repair".into())
            .await?;
        assert!(crate::lesson_drafts::teaching_completed(draft_body, "teaching-policy").await?);
        Ok(())
    })
    .await?;
    assert_eq!(
        curriculum
            .lesson_draft(&job.id, &target)
            .await?
            .unwrap()
            .candidate,
        draft_body
    );
    assert!(LearningRepository::new(database.clone())
        .get(&program.summary.id)
        .await?
        .modules[0]
        .lessons[0]
        .blocks
        .is_empty());
    let activity = curriculum::LearningGenerationActivity {
        phase: curriculum::LearningGenerationPhase::Evidence,
        checks_completed: 7,
        checks_total: 10,
        checks_reused: 2,
        ..Default::default()
    };
    let snapshot = serde_json::to_value(&activity)?;
    jobs(&database)
        .progress(&job.id, 1, "Prepared one lesson", Some(&snapshot))
        .await?;
    assert!(
        jobs(&database)
            .progress(&job.id, 0, "An older heartbeat", Some(&snapshot))
            .await?
    );
    let after_delayed_heartbeat = curriculum.job(&job.id).await?;
    assert_eq!(after_delayed_heartbeat.progress_completed, 1);
    assert_eq!(
        after_delayed_heartbeat.progress_message,
        "Prepared one lesson"
    );
    assert!(jobs(&database)
        .progress(&job.id, 0, "Backwards", None)
        .await
        .is_err());
    curriculum
        .save_lesson_checkpoint(
            &job.id,
            &target,
            "completed-query",
            serde_json::json!({"query":"public subject terms"}),
        )
        .await?;

    // Process death retains the same queued job and its unpublished draft.
    // Explicit retry after a failure copies these checkpoints to a child.
    jobs(&database)
        .recover(LESSON_PREPARATION, RecoveryPolicy::Requeue)
        .await?;
    let interrupted = curriculum.job(&job.id).await?;
    assert_eq!(interrupted.status, LearningGenerationJobStatus::Pending);
    assert!(interrupted.finished_at.is_none());
    assert_eq!(interrupted.activity, Some(activity.clone()));
    assert!(jobs(&database).claim(&job.id).await?.is_some());
    jobs(&database)
        .fail(
            &job.id,
            "generation_failed",
            "Synthetic failure after restart",
        )
        .await?;
    let retry_request = LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: job.id.clone(),
        expected_revision: program.summary.revision,
    };
    let retry = curriculum.retry_job(&retry_request).await?;
    assert_eq!(retry.activity, Some(activity));
    assert_eq!(
        curriculum
            .lesson_checkpoint(&retry.id, &target, "completed-query")
            .await?,
        Some(serde_json::json!({"query":"public subject terms"}))
    );
    assert_eq!(retry.retry_of_job_id.as_deref(), Some(job.id.as_str()));
    assert_eq!(curriculum.retry_job(&retry_request).await?.id, retry.id);
    let mut replay_mismatch = retry_request.clone();
    replay_mismatch.job_id = retry.id.clone();
    assert!(curriculum.retry_job(&replay_mismatch).await.is_err());

    assert!(jobs(&database).claim(&retry.id).await?.is_some());
    let reopened = LearningCurriculumRepository::new(database.clone());
    crate::lesson_drafts::run(&database, &reopened, &retry.id, &target, async {
        let mut augmented = program.sources.clone();
        let mut additional = augmented[0].clone();
        additional.id = uuid::Uuid::new_v4().to_string();
        additional.excerpt = "Additional research never grants publication approval.".into();
        augmented.push(additional);
        let authoring = crate::lesson_drafts::reusable_authoring("same-lesson-request", &augmented)
            .await?
            .expect("additional research retains the authoring context");
        assert_eq!(authoring.input_hash, "matching-inputs");
        assert_eq!(
            authoring.prompt,
            "Original authoring prompt and citation order"
        );
        assert_eq!(authoring.sources.len(), program.sources.len());
        assert_eq!(authoring.sources[0].id, program.sources[0].id);
        assert!(
            crate::lesson_drafts::reusable_authoring("different-lesson-request", &augmented)
                .await?
                .is_none()
        );
        augmented[0]
            .excerpt
            .push_str(" Changed original reference.");
        assert!(
            crate::lesson_drafts::reusable_authoring("same-lesson-request", &augmented)
                .await?
                .is_none()
        );
        assert!(
            crate::lesson_drafts::reusable_authoring("same-lesson-request", &[])
                .await?
                .is_none()
        );
        assert_eq!(
            crate::lesson_drafts::resume("matching-inputs".into())
                .await?
                .as_deref(),
            Some(draft_body)
        );
        let formatted =
            serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(draft_body)?)?;
        assert_eq!(
            crate::lesson_drafts::pending_repair(&formatted)
                .await?
                .as_deref(),
            Some("failed-checks-to-repair")
        );
        assert_eq!(
            crate::lesson_drafts::claim_inventory(&formatted)
                .await?
                .as_deref(),
            Some("audited-inventory")
        );
        assert!(crate::lesson_drafts::claim_inventory("changed draft")
            .await?
            .is_none());
        assert!(crate::lesson_drafts::teaching_completed(draft_body, "teaching-policy").await?);
        assert!(!crate::lesson_drafts::teaching_completed(draft_body, "new-policy").await?);
        assert!(
            !crate::lesson_drafts::teaching_completed("changed draft", "teaching-policy").await?
        );
        assert!(
            crate::lesson_drafts::resume("changed-source-or-prompt".into())
                .await?
                .is_none()
        );
        assert!(!crate::lesson_drafts::teaching_completed(draft_body, "teaching-policy").await?);
        crate::lesson_drafts::resume("matching-inputs".into()).await?;
        crate::lesson_drafts::save("changed draft").await?;
        crate::lesson_drafts::save(draft_body).await?;
        assert!(crate::lesson_drafts::claim_inventory(draft_body)
            .await?
            .is_none());
        assert!(crate::lesson_drafts::pending_repair(draft_body)
            .await?
            .is_none());
        assert!(!crate::lesson_drafts::teaching_completed(draft_body, "teaching-policy").await?);
        Ok(())
    })
    .await?;
    assert!(reopened
        .save_lesson_draft(
            &job.id,
            &target,
            crate::lesson_drafts::Draft {
                input_hash: "matching-inputs".into(),
                candidate: "should not overwrite an interrupted job".into(),
                teaching_receipt: None,
                claim_inventory: None,
                pending_repair: None,
                teaching_passes: None,
            }
        )
        .await
        .is_err());
    let before_revision: i64 =
        sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&program.summary.id)
            .fetch_one(&pool)
            .await?;
    let mut broken = crate::dto::PreparedLearningLesson {
        verification: None,
        blocks: vec![crate::dto::LearningBlockDto::new(
            crate::dto::LearningBlockKind::Explanation,
            "A staged explanation".into(),
            "This should roll back with the transaction.".into(),
            vec![],
            vec![],
        )],
        questions: vec![crate::dto::LessonQuestion {
            id: duplicate_question_id.clone(),
            kind: crate::dto::LessonQuestionKind::Practice,
            prompt: "A conflicting item".into(),
            options: vec!["One".into(), "Two".into()],
            source_ids: vec![],
        }],
        // Keyed, so the question joins the bank and meets the conflict.
        keys: vec![crate::dto::LessonAnswerKey {
            question_id: duplicate_question_id,
            correct_index: 0,
            explanation: "One is the answer.".into(),
            rationales: vec![],
        }],
    };
    broken.verification = Some(crate::content_verification::tests::attest(&target, &broken));
    assert!(curriculum
        .publish_prepared_lessons(&retry.id, before_revision, &[(target.clone(), broken)])
        .await
        .is_err());
    let preparation: String =
        sqlx::query_scalar("SELECT preparation FROM learning_lessons WHERE id=?")
            .bind(&target)
            .fetch_one(&pool)
            .await?;
    assert_eq!(preparation, "outline");
    let block_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM learning_blocks WHERE lesson_id=?")
            .bind(&target)
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        block_count, 0,
        "the staged block must roll back with the duplicate question"
    );
    let after_failure: i64 =
        sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&program.summary.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(after_failure, before_revision);

    let mut good = crate::dto::PreparedLearningLesson {
        verification: None,
        blocks: vec![crate::dto::LearningBlockDto::new(
            crate::dto::LearningBlockKind::Explanation,
            "Verified teaching fixture".into(),
            "A persisted explanation.".into(),
            vec![],
            vec![],
        )],
        questions: vec![],
        keys: vec![],
    };
    good.verification = Some(crate::content_verification::tests::attest(&target, &good));
    curriculum
        .save_lesson_checkpoint(
            &retry.id,
            &target,
            crate::generation_jobs::PREPARED.as_str(),
            serde_json::to_value(&good)?,
        )
        .await?;
    // Interrupt after all expensive work, immediately before publication.
    jobs(&database).suspend(&retry.id).await?;
    assert!(curriculum
        .save_lesson_checkpoint(&retry.id, &target, "late-write", serde_json::json!(true))
        .await
        .is_err());
    jobs(&database)
        .recover(LESSON_PREPARATION, RecoveryPolicy::Requeue)
        .await?;
    assert!(jobs(&database).claim(&retry.id).await?.is_some());
    let good = serde_json::from_value(
        curriculum
            .lesson_checkpoint(
                &retry.id,
                &target,
                crate::generation_jobs::PREPARED.as_str(),
            )
            .await?
            .unwrap(),
    )?;
    curriculum
        .publish_prepared_lessons(&retry.id, before_revision, &[(target.clone(), good)])
        .await?;
    let completed = curriculum.job(&retry.id).await?;
    assert_eq!(completed.status, LearningGenerationJobStatus::Completed);
    assert!(completed.finished_at.is_some());
    jobs(&database)
        .recover(LESSON_PREPARATION, RecoveryPolicy::Requeue)
        .await?;
    assert!(
        jobs(&database).claim(&retry.id).await?.is_none(),
        "Redelivering a completed job cannot publish twice"
    );
    let prepared: String =
        sqlx::query_scalar("SELECT preparation FROM learning_lessons WHERE id=?")
            .bind(&target)
            .fetch_one(&pool)
            .await?;
    assert_eq!(prepared, "ready");
    let published_plan = curriculum.plan(&program.summary.id).await?;
    let published_snapshot = published_plan
        .accepted_revision
        .expect("published snapshot");
    assert_eq!(
        published_snapshot.revision_number,
        accepted.revision_number + 1
    );
    assert_eq!(
        published_snapshot.parent_revision_id.as_deref(),
        Some(accepted.id.as_str())
    );
    assert_eq!(
        published_snapshot.modules[0].lessons[0].state,
        LearningCurriculumLessonState::Ready
    );
    Ok(())
}

/// A job interrupted after research but before its first draft is saved resumes
/// from the kept authoring context alone.
#[tokio::test]
async fn a_kept_authoring_context_resumes_a_lesson_that_never_saved_a_draft() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let curriculum = LearningCurriculumRepository::new(database.clone());
    let target = curriculum
        .plan(&program.summary.id)
        .await?
        .accepted_revision
        .expect("accepted")
        .modules[0]
        .lessons[0]
        .id
        .clone();
    let job = curriculum
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[target]}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert!(jobs(&database).claim(&job.id).await?.is_some());
    crate::lesson_drafts::run(&database, &curriculum, &job.id, &target, async {
        crate::lesson_drafts::keep_authoring(
            "lesson-request",
            &crate::lesson_drafts::AuthoringContext {
                input_hash: "hash-of-the-research".into(),
                prompt: "Prompt written after research".into(),
                sources: program.sources.clone(),
                reference_hashes: crate::teaching::versions(&program.sources),
            },
        )
        .await
    })
    .await?;
    assert!(curriculum.lesson_draft(&job.id, &target).await?.is_none());

    crate::lesson_drafts::run(&database, &curriculum, &job.id, &target, async {
        let kept = crate::lesson_drafts::reusable_authoring("lesson-request", &program.sources)
            .await?
            .expect("the kept context is found without a saved draft");
        assert_eq!(kept.input_hash, "hash-of-the-research");
        assert_eq!(kept.prompt, "Prompt written after research");

        let mut changed = program.sources.clone();
        changed[0].excerpt.push_str(" Changed original reference.");
        assert!(
            crate::lesson_drafts::reusable_authoring("lesson-request", &changed)
                .await?
                .is_none()
        );
        assert!(crate::lesson_drafts::reusable_authoring(
            "another-lesson-request",
            &program.sources
        )
        .await?
        .is_none());
        Ok(())
    })
    .await
}

async fn shared_file_pool(directory: &std::path::Path) -> Result<SqlitePool> {
    let path = directory.join("plan.sqlite");
    lattice_core::shared::testing::sqlite::write_migrated(&path).await?;
    let options = crate::test_support::file_options(path);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    Ok(pool)
}

#[tokio::test]
async fn loading_a_seeded_plan_takes_no_write_lock() -> Result<()> {
    let directory = tempfile::tempdir().unwrap();
    let pool = shared_file_pool(directory.path()).await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let seeded = repo.plan(&program.summary.id).await?;
    let writer = pool.begin_with("BEGIN IMMEDIATE").await?;
    let loaded = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        repo.plan(&program.summary.id),
    )
    .await
    .expect("Loading a seeded plan must not wait for the write lock")?;
    assert_eq!(
        loaded.accepted_revision.unwrap().id,
        seeded.accepted_revision.unwrap().id
    );
    writer.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn concurrent_plan_loads_of_a_legacy_program_seed_one_accepted_revision() -> Result<()> {
    let directory = tempfile::tempdir().unwrap();
    let pool = shared_file_pool(directory.path()).await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let accepted_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM learning_curriculum_revisions WHERE program_id=? AND status='accepted'",
    )
    .bind(&program.summary.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(accepted_before, 0);
    let (left, right) = tokio::join!(
        repo.plan(&program.summary.id),
        repo.plan(&program.summary.id)
    );
    assert_eq!(
        left?.accepted_revision.unwrap().id,
        right?.accepted_revision.unwrap().id
    );
    let accepted_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM learning_curriculum_revisions WHERE program_id=? AND status='accepted'",
    )
    .bind(&program.summary.id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(accepted_after, 1);
    Ok(())
}

fn module_request(
    program: &LearningProgramDto,
    module: usize,
) -> StartLearningModuleJobsRequestDto {
    StartLearningModuleJobsRequestDto {
        operation_id: stable_job_operation_id(
            &program.summary.id,
            &format!("module:{}", program.modules[module].id),
            program.summary.revision,
        ),
        program_id: program.summary.id.clone(),
        module_id: program.modules[module].id.clone(),
        expected_revision: program.summary.revision,
    }
}

async fn lesson_of(pool: &SqlitePool, job: &LearningGenerationJob) -> Result<String> {
    sqlx::query_scalar("SELECT json_extract(requested_json,'$.lessonIds[0]') FROM jobs WHERE id=?")
        .bind(&job.id)
        .fetch_one(pool)
        .await
        .map_err(AppError::from)
}

async fn lessons_of(pool: &SqlitePool, jobs: &[LearningGenerationJob]) -> Result<Vec<String>> {
    let mut lessons = Vec::new();
    for job in jobs {
        lessons.push(lesson_of(pool, job).await?);
    }
    Ok(lessons)
}

fn lesson_ids(program: &LearningProgramDto, module: usize) -> Vec<String> {
    program.modules[module]
        .lessons
        .iter()
        .map(|l| l.id.clone())
        .collect()
}

async fn make_ready(pool: &SqlitePool, lesson: &str) -> Result<()> {
    sqlx::query("UPDATE learning_lessons SET preparation='ready' WHERE id=?")
        .bind(lesson)
        .execute(pool)
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_module_queues_a_job_for_each_unprepared_lesson_in_course_order() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let queued = repo.start_module_jobs(&module_request(&program, 1)).await?;
    assert_eq!(lessons_of(&pool, &queued).await?, lesson_ids(&program, 1));
    for job in &queued {
        assert_eq!(job.status, LearningGenerationJobStatus::Pending);
        assert_eq!(job.progress_total, 1);
    }
    let listed = repo.jobs(&program.summary.id).await?;
    assert_eq!(
        listed.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        queued.iter().map(|j| j.id.clone()).collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test]
async fn a_module_skips_a_lesson_that_is_ready() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let lessons = lesson_ids(&program, 0);
    make_ready(&pool, &lessons[0]).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let queued = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(lessons_of(&pool, &queued).await?, vec![lessons[1].clone()]);
    Ok(())
}

#[tokio::test]
async fn a_module_returns_the_job_of_a_lesson_already_queued() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let lessons = lesson_ids(&program, 0);
    let repo = LearningCurriculumRepository::new(database.clone());
    let existing = repo
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[lessons[1]]}).to_string(),
            progress_total: 1,
        })
        .await?;
    let queued = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[1].id, existing.id);
    assert_ne!(queued[0].id, existing.id);
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn repeating_a_module_request_returns_the_same_jobs() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let request = module_request(&program, 0);
    let first = repo.start_module_jobs(&request).await?;
    let again = repo.start_module_jobs(&request).await?;
    assert_eq!(first.len(), 2);
    assert_eq!(
        first.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        again.iter().map(|j| j.id.clone()).collect::<Vec<_>>()
    );
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_module_with_nothing_to_prepare_queues_nothing() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    for lesson in lesson_ids(&program, 0) {
        make_ready(&pool, &lesson).await?;
    }
    let repo = LearningCurriculumRepository::new(database.clone());
    let queued = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert!(queued.is_empty());
    assert!(repo.jobs(&program.summary.id).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_module_request_against_a_stale_revision_queues_nothing() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let mut stale = module_request(&program, 0);
    stale.expected_revision += 1;
    let error = repo.start_module_jobs(&stale).await.unwrap_err();
    assert!(error.to_string().contains("Program changed"), "{error}");
    assert!(repo.jobs(&program.summary.id).await?.is_empty());
    let queued = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(queued.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_module_request_against_an_inactive_program_is_refused() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = fixture();
    LearningRepository::new(database.clone())
        .create(&program)
        .await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let error = repo
        .start_module_jobs(&module_request(&program, 0))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not active"), "{error}");
    assert!(repo.jobs(&program.summary.id).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_module_skips_a_lesson_that_waits_for_the_users_review() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let lessons = lesson_ids(&program, 0);
    let repo = LearningCurriculumRepository::new(database.clone());
    let held = repo
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[lessons[0]]}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert!(jobs(&database).claim(&held.id).await?.is_some());
    jobs(&database)
        .fail(&held.id, "generation_failed", "Held for review")
        .await?;
    sqlx::query("INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) VALUES(?,?,?,'needs_review',0,'sha','fixture',1,1)")
        .bind(&lessons[0])
        .bind(&program.summary.id)
        .bind(&held.id)
        .execute(&pool)
        .await?;
    let queued = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(lessons_of(&pool, &queued).await?, vec![lessons[1].clone()]);
    Ok(())
}

#[tokio::test]
async fn a_job_names_the_lessons_it_prepares() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let lessons = lesson_ids(&program, 0)[..1].to_vec();
    let repo = LearningCurriculumRepository::new(database.clone());
    let job = repo
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":lessons}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert_eq!(job.lesson_ids, lessons);
    assert_eq!(repo.job(&job.id).await?.lesson_ids, lessons);
    assert_eq!(repo.jobs(&program.summary.id).await?[0].lesson_ids, lessons);
    Ok(())
}

#[tokio::test]
async fn cancelling_a_queued_lesson_and_preparing_the_module_again_requeues_it() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool);
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let first_jobs = repo
        .start_module_jobs(&module_request(&program, 0))
        .await
        .unwrap();
    repo.cancel_job(&LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: first_jobs[1].id.clone(),
        expected_revision: program.summary.revision,
    })
    .await
    .unwrap();
    let second_jobs = repo
        .start_module_jobs(&module_request(&program, 0))
        .await
        .unwrap();
    assert_eq!(second_jobs.len(), 2);
    assert_eq!(second_jobs[0].id, first_jobs[0].id);
    assert_eq!(second_jobs[0].status, LearningGenerationJobStatus::Pending);
    assert_ne!(second_jobs[1].id, first_jobs[1].id);
    assert_eq!(second_jobs[1].status, LearningGenerationJobStatus::Pending);
    assert_eq!(
        second_jobs[1].retry_of_job_id.as_deref(),
        Some(first_jobs[1].id.as_str())
    );
    Ok(())
}

async fn three_module_program(database: &Database) -> Result<LearningProgramDto> {
    let repo = LearningRepository::new(database.clone());
    let mut program = fixture();
    let mut third = program.modules[1].clone();
    third.id = crate::test_support::id();
    third.title = "Module 2".into();
    for (index, lesson) in third.lessons.iter_mut().enumerate() {
        lesson.id = crate::test_support::id();
        lesson.title = format!("Lesson 2-{index}");
    }
    program.modules.push(third);
    program.summary.module_count = 3;
    program.summary.lesson_count = 6;
    repo.create(&program).await?;
    repo.accept(&AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await?;
    repo.get(&program.summary.id).await
}

fn lessons_across(program: &LearningProgramDto, modules: &[usize]) -> Vec<String> {
    modules
        .iter()
        .flat_map(|module| lesson_ids(program, *module))
        .collect()
}

#[tokio::test]
async fn ahead_of_a_first_module_lesson_admits_the_untried_lessons_of_it_and_the_next_module_in_course_order(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let queued = repo
        .start_jobs_ahead(&program.summary.id, &lesson_ids(&program, 0)[1])
        .await?;
    assert_eq!(
        lessons_of(&pool, &queued).await?,
        lessons_across(&program, &[0, 1])
    );
    for job in &queued {
        assert_eq!(job.status, LearningGenerationJobStatus::Pending);
        assert_eq!(job.progress_total, 1);
    }
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 4);
    Ok(())
}

#[tokio::test]
async fn ahead_of_a_lesson_of_the_last_module_admits_only_that_modules_untried_lessons(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let queued = repo
        .start_jobs_ahead(&program.summary.id, &lesson_ids(&program, 2)[0])
        .await?;
    assert_eq!(lessons_of(&pool, &queued).await?, lesson_ids(&program, 2));
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn ahead_skips_a_lesson_whose_job_failed_or_was_cancelled_and_a_module_request_still_retries_it(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let first = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(first.len(), 2);
    assert!(jobs(&database).claim(&first[0].id).await?.is_some());
    jobs(&database)
        .fail(&first[0].id, "generation_failed", "The model stopped")
        .await?;
    repo.cancel_job(&LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: first[1].id.clone(),
        expected_revision: program.summary.revision,
    })
    .await?;
    let ahead = repo
        .start_jobs_ahead(&program.summary.id, &lesson_ids(&program, 0)[0])
        .await?;
    assert_eq!(lessons_of(&pool, &ahead).await?, lesson_ids(&program, 1));
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 4);

    let again = repo.start_module_jobs(&module_request(&program, 0)).await?;
    assert_eq!(again.len(), 2);
    for (retry, old) in again.iter().zip(&first) {
        assert_eq!(retry.retry_of_job_id.as_deref(), Some(old.id.as_str()));
        assert_eq!(retry.status, LearningGenerationJobStatus::Pending);
    }
    Ok(())
}

#[tokio::test]
async fn ahead_skips_lessons_that_are_ready_completed_or_held_for_review() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let first = lesson_ids(&program, 0);
    let second = lesson_ids(&program, 1);
    make_ready(&pool, &first[0]).await?;
    sqlx::query("UPDATE learning_lessons SET completed=1 WHERE id=?")
        .bind(&first[1])
        .execute(&pool)
        .await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let held = repo
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[second[0]]}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert!(jobs(&database).claim(&held.id).await?.is_some());
    jobs(&database)
        .fail(&held.id, "generation_failed", "Held for review")
        .await?;
    sqlx::query("INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) VALUES(?,?,?,'needs_review',0,'sha','fixture',1,1)")
        .bind(&second[0])
        .bind(&program.summary.id)
        .bind(&held.id)
        .execute(&pool)
        .await?;
    let queued = repo
        .start_jobs_ahead(&program.summary.id, &first[0])
        .await?;
    assert_eq!(lessons_of(&pool, &queued).await?, vec![second[1].clone()]);
    Ok(())
}

#[tokio::test]
async fn calling_ahead_twice_admits_nothing_new() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let lesson = &lesson_ids(&program, 0)[0];
    let first = repo.start_jobs_ahead(&program.summary.id, lesson).await?;
    let again = repo.start_jobs_ahead(&program.summary.id, lesson).await?;
    assert_eq!(first.len(), 4);
    assert!(again.is_empty());
    assert_eq!(repo.jobs(&program.summary.id).await?.len(), 4);
    Ok(())
}

#[tokio::test]
async fn ahead_succeeds_after_the_programs_revision_changed() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    sqlx::query("UPDATE learning_programs SET revision=revision+1 WHERE id=?")
        .bind(&program.summary.id)
        .execute(&pool)
        .await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let error = repo
        .start_module_jobs(&module_request(&program, 0))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Program changed"), "{error}");
    let queued = repo
        .start_jobs_ahead(&program.summary.id, &lesson_ids(&program, 0)[0])
        .await?;
    assert_eq!(
        lessons_of(&pool, &queued).await?,
        lessons_across(&program, &[0, 1])
    );
    Ok(())
}

#[tokio::test]
async fn ahead_refuses_a_lesson_of_another_course_and_a_draft_course() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let other = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let error = repo
        .start_jobs_ahead(&program.summary.id, &lesson_ids(&other, 0)[0])
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::InvalidInput(message) if message == "That lesson is not in this course."),
        "{error}"
    );

    let draft = fixture();
    LearningRepository::new(database.clone())
        .create(&draft)
        .await?;
    let error = repo
        .start_jobs_ahead(&draft.summary.id, &lesson_ids(&draft, 0)[0])
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not active"), "{error}");
    assert!(repo.jobs(&program.summary.id).await?.is_empty());
    assert!(repo.jobs(&draft.summary.id).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_oversized_job_request_is_refused_before_it_is_read() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let error = LearningCurriculumRepository::new(database.clone())
        .start_lesson_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: "x".repeat(70 * 1024),
            progress_total: 1,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::InvalidInput(message) if message == "Generation job input is too large."),
        "{error}"
    );
    Ok(())
}

#[tokio::test]
async fn start_selected_lesson_jobs_orders_cross_module_skips_ready_and_held_and_is_idempotent(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let m1 = lesson_ids(&program, 1);
    let m2 = lesson_ids(&program, 2);

    // Mark m0[0] ready, hold m1[0] for review.
    make_ready(&pool, &m0[0]).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let held = repo
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds":[m1[0]]}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert!(jobs(&database).claim(&held.id).await?.is_some());
    jobs(&database)
        .fail(&held.id, "generation_failed", "Held for review")
        .await?;
    sqlx::query(
        "INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) \
         VALUES(?,?,?,'needs_review',0,'sha','fixture',1,1)",
    )
    .bind(&m1[0])
    .bind(&program.summary.id)
    .bind(&held.id)
    .execute(&pool)
    .await?;

    // Request out-of-order + duplicate IDs across modules 0, 1, 2.
    let request = StartLearningLessonsJobsRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        lesson_ids: vec![
            m2[1].clone(),
            m0[0].clone(),
            m1[1].clone(),
            m1[0].clone(),
            m0[1].clone(),
            m2[1].clone(),
        ],
        expected_revision: program.summary.revision,
    };
    let queued = repo.start_selected_lesson_jobs(&request).await?;
    assert_eq!(
        lessons_of(&pool, &queued).await?,
        vec![m0[1].clone(), m1[1].clone(), m2[1].clone()]
    );

    // Replay with the same operation_id returns identical jobs.
    let replayed = repo.start_selected_lesson_jobs(&request).await?;
    assert_eq!(
        replayed.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        queued.iter().map(|j| j.id.clone()).collect::<Vec<_>>()
    );

    // Repeating with a new operation_id reuses the already-queued jobs (zero duplicates).
    let deduped = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            ..request.clone()
        })
        .await?;
    assert_eq!(
        deduped.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        queued.iter().map(|j| j.id.clone()).collect::<Vec<_>>()
    );

    // When none of the selected lessons are preparable, stale revision is still rejected
    // and valid revision returns an empty vec.
    let stale_err = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone(), m1[0].clone()],
            expected_revision: program.summary.revision + 1,
        })
        .await
        .unwrap_err();
    assert!(
        stale_err.to_string().contains("Program changed"),
        "{stale_err}"
    );

    let none_preparable = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone(), m1[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await?;
    assert!(none_preparable.is_empty());

    // Empty lesson_ids and foreign lesson_id are rejected.
    let empty_err = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: Vec::new(),
            expected_revision: program.summary.revision,
        })
        .await
        .unwrap_err();
    assert!(matches!(empty_err, AppError::InvalidInput(_)));

    let other = active_program(&database).await?;
    let foreign_err = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![lesson_ids(&other, 0)[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await
        .unwrap_err();
    assert!(matches!(foreign_err, AppError::InvalidInput(_)));
    Ok(())
}

#[tokio::test]
async fn reset_lesson_preparation_cancels_active_and_quiz_jobs_wipes_artifacts_and_preserves_notes(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let m1 = lesson_ids(&program, 1);
    let repo = LearningCurriculumRepository::new(database.clone());
    let store = jobs(&database);

    // Queue m0[0] (running with checkpoint + staged draft), m0[1] (paused/cancelled),
    // and m1[0] (failed).
    let queued = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone(), m0[1].clone(), m1[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await?;
    assert!(store.claim(&queued[0].id).await?.is_some());
    store
        .put_checkpoint(
            &queued[0].id,
            &lesson_checkpoint_key(&m0[0], "draft"),
            &serde_json::json!({"ok": true}),
        )
        .await?;
    store
        .update_staged(&queued[0].id, |_| {
            Ok(serde_json::json!({"drafts": {m0[0].clone(): {"input_hash": "h", "candidate": "c"}}}))
        })
        .await?;

    repo.cancel_job(&LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: queued[1].id.clone(),
        expected_revision: program.summary.revision,
    })
    .await?;

    assert!(store.claim(&queued[2].id).await?.is_some());
    store
        .fail(&queued[2].id, "generation_failed", "Broken model")
        .await?;

    // Also add an active quiz_bank job for m0[0] and an unrelated one for m1[1].
    let quiz_m0_0 = crate::quiz_bank_jobs::queue_bank(
        &database,
        &op_id(),
        &program.summary.id,
        &crate::dto::LearningQuizScopeDto {
            kind: crate::dto::LearningQuizScopeKind::Lesson,
            id: Some(m0[0].clone()),
        },
        false,
    )
    .await?;
    let quiz_m1_1 = crate::quiz_bank_jobs::queue_bank(
        &database,
        &op_id(),
        &program.summary.id,
        &crate::dto::LearningQuizScopeDto {
            kind: crate::dto::LearningQuizScopeKind::Lesson,
            id: Some(m1[1].clone()),
        },
        false,
    )
    .await?;

    // Populate verification/review/claims/findings/checker examples/note link on m0[0].
    sqlx::query(
        "INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) \
         VALUES(?,?,?,'needs_review',0,'sha','fixture',1,1)",
    )
    .bind(&m0[0])
    .bind(&program.summary.id)
    .bind(&queued[0].id)
    .execute(&pool)
    .await?;
    let claim_id = op_id();
    sqlx::query(
        "INSERT INTO learning_lesson_claims(claim_id,lesson_id,unit_index,unit_kind,field,quote,statement,state_json,evidence_json,updated_at) \
         VALUES(?,?,0,'block','body','q','s','{\"kind\":\"waiting\"}','[]',1)",
    )
    .bind(&claim_id)
    .bind(&m0[0])
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_lesson_claim_events(claim_id,ordinal,actor,kind,payload_json,job_id,at) \
         VALUES(?,0,'machine','extracted','{}',?,1)",
    )
    .bind(&claim_id)
    .bind(&queued[0].id)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_lesson_audits(lesson_id,draft_sha256,verifier_model,policy,state,batches_json,started_at) \
         VALUES(?,'sha','verifier','p','completed','[]',1)",
    )
    .bind(&m0[0])
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_lesson_teaching_findings(lesson_id,finding_key,kind,site,unit_index,unit_title,unit_sha256,note,repairs,state,found_at) \
         VALUES(?,'k1','teaching','section',0,'T','sha','n',0,'waiting',1)",
    )
    .bind(&m0[0])
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_lesson_verifications(lesson_id,program_id,policy,content_sha256,report_json,checked_at) \
         VALUES(?,?,'p','sha','{}',1)",
    )
    .bind(&m0[0])
    .bind(&program.summary.id)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) \
         VALUES(?,0,'explanation','T','Body','[]')",
    )
    .bind(&m0[0])
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_checker_examples(id,program_id,lesson_id,claim_id,checker_model,context_window,policy,claim,passages_json,local_verdict,label,label_source,at) \
         VALUES(?,?,?,?, 'c', 8192, 'p', 'cl', '[]', 'v', 'true', 'user_confirm', 1)",
    )
    .bind(op_id())
    .bind(&program.summary.id)
    .bind(&m0[0])
    .bind(&claim_id)
    .execute(&pool)
    .await?;

    // Create a learner note link for m0[0] that MUST survive reset.
    let (note_id, created) = LearningRepository::new(database.clone())
        .ensure_lesson_note(&program.summary.id, &m0[0], "Note", "My notes")
        .await?;
    assert!(created);
    assert!(!note_id.is_empty());

    // Reset all three lessons (none are 'ready' yet, so program revision stays unchanged).
    let reset_req = ResetLearningLessonPreparationRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        lesson_ids: vec![m1[0].clone(), m0[0].clone(), m0[1].clone()],
        expected_revision: program.summary.revision,
    };
    let result = repo.reset_lesson_preparation(&reset_req).await?;
    assert_eq!(
        result.reset_lesson_ids,
        vec![m0[0].clone(), m0[1].clone(), m1[0].clone()]
    );
    assert_eq!(result.program_revision, program.summary.revision);
    assert!(result.cancelled_job_ids.contains(&queued[0].id));
    assert!(result.cancelled_job_ids.contains(&queued[1].id));
    assert!(result.cancelled_job_ids.contains(&queued[2].id));
    assert!(result.cancelled_job_ids.contains(&quiz_m0_0));
    assert!(!result.cancelled_job_ids.contains(&quiz_m1_1));

    // Unrelated quiz bank job stays pending.
    assert_eq!(store.get(&quiz_m1_1).await?.status, JobStatus::Pending);

    // Every reset lesson job is cancelled with error_message = NULL, preparation_reset,
    // no checkpoints, and no staged_result_json.
    for job in &queued {
        let row = store.get(&job.id).await?;
        assert_eq!(row.status, JobStatus::Cancelled);
        assert_eq!(row.error_message, None);
        assert_eq!(row.error_code.as_deref(), Some("preparation_reset"));
        assert!(row.staged_result.is_none());
        assert!(store.checkpoints_with_prefix(&job.id, "").await?.is_empty());
    }
    let plan = repo.plan(&program.summary.id).await?;
    assert!(plan
        .jobs
        .iter()
        .filter(|j| j.kind == LearningGenerationJobKind::LessonPreparation)
        .all(|j| {
            j.status == LearningGenerationJobStatus::Cancelled
                && j.ended_by == Some(LearningJobEndReason::Reset)
        }));

    // All lesson preparation artifacts are deleted; note link is preserved.
    for table in [
        "learning_blocks",
        "learning_lesson_reviews",
        "learning_lesson_claims",
        "learning_lesson_audits",
        "learning_lesson_teaching_findings",
        "learning_lesson_verifications",
        "learning_checker_examples",
    ] {
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE lesson_id=?"
        )))
        .bind(&m0[0])
        .fetch_one(&pool)
        .await?;
        assert_eq!(count, 0, "expected {table} cleared for reset lesson");
    }
    let claim_events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM learning_lesson_claim_events WHERE claim_id=?")
            .bind(&claim_id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(claim_events, 0);
    let note_links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM learning_lesson_note_links WHERE program_id=? AND lesson_id=?",
    )
    .bind(&program.summary.id)
    .bind(&m0[0])
    .fetch_one(&pool)
    .await?;
    assert_eq!(note_links, 1);

    // Re-preparing m0[0] after reset cleanly creates a fresh Pending job.
    let re_queued = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone()],
            expected_revision: result.program_revision,
        })
        .await?;
    assert_eq!(re_queued.len(), 1);
    assert_eq!(re_queued[0].status, LearningGenerationJobStatus::Pending);
    assert_eq!(re_queued[0].ended_by, None);
    Ok(())
}

#[tokio::test]
async fn reset_ready_lesson_reverts_to_outline_updates_curriculum_snapshot_and_replays_idempotently(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let repo = LearningCurriculumRepository::new(database.clone());

    // Mark m0[0] ready & completed, seed accepted snapshot with Ready/Completed state.
    sqlx::query("UPDATE learning_lessons SET preparation='ready', curriculum_state='ready', completed=1 WHERE id=?")
        .bind(&m0[0])
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) \
         VALUES(?,0,'explanation','T','Body','[]')",
    )
    .bind(&m0[0])
    .execute(&pool)
    .await?;
    let initial_plan = repo.plan(&program.summary.id).await?;
    assert_eq!(
        initial_plan.accepted_revision.as_ref().unwrap().modules[0].lessons[0].state,
        LearningCurriculumLessonState::Completed
    );

    let reset_op = op_id();
    let request = ResetLearningLessonPreparationRequestDto {
        operation_id: reset_op.clone(),
        program_id: program.summary.id.clone(),
        lesson_ids: vec![m0[0].clone()],
        expected_revision: program.summary.revision,
    };
    let res = repo.reset_lesson_preparation(&request).await?;
    assert_eq!(res.program_revision, program.summary.revision + 1);
    assert_eq!(res.reset_lesson_ids, vec![m0[0].clone()]);

    let (prep, state, completed): (String, String, i64) = sqlx::query_as(
        "SELECT preparation, curriculum_state, completed FROM learning_lessons WHERE id=?",
    )
    .bind(&m0[0])
    .fetch_one(&pool)
    .await?;
    assert_eq!(prep, "outline");
    assert_eq!(state, "outline");
    assert_eq!(completed, 0);

    let after_plan = repo.plan(&program.summary.id).await?;
    assert_eq!(after_plan.program_revision, res.program_revision);
    let accepted = after_plan.accepted_revision.unwrap();
    curriculum::validate_curriculum(&accepted)?;
    assert_eq!(
        accepted.modules[0].lessons[0].state,
        LearningCurriculumLessonState::Outline
    );

    // Replaying with same operation_id returns identical result even after revision bumped.
    let replayed = repo.reset_lesson_preparation(&request).await?;
    assert_eq!(replayed.program_revision, res.program_revision);
    assert_eq!(replayed.reset_lesson_ids, res.reset_lesson_ids);

    // Reusing the same operation_id with different lesson_ids fails.
    let conflict = repo
        .reset_lesson_preparation(&ResetLearningLessonPreparationRequestDto {
            lesson_ids: vec![m0[1].clone()],
            ..request
        })
        .await
        .unwrap_err();
    assert!(matches!(conflict, AppError::InvalidInput(_)));
    Ok(())
}

#[tokio::test]
async fn reset_strips_only_selected_lesson_from_legacy_multi_lesson_job() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let store = jobs(&database);
    let repo = LearningCurriculumRepository::new(database.clone());

    let admitted = store
        .submit(&lattice_core::shared::runtime::jobs::NewJob {
            kind: LESSON_PREPARATION.into(),
            subject_id: Some(program.summary.id.clone()),
            operation_id: op_id(),
            payload_hash: "a".repeat(64),
            requested: serde_json::json!({"lessonIds": [m0[0], m0[1]]}),
            progress_total: 2,
            message: "Running".into(),
        })
        .await?;
    sqlx::query(
        "INSERT INTO learning_jobs(job_id,program_id,base_revision_number,content_revision) VALUES(?,?,?,1)",
    )
    .bind(&admitted.id)
    .bind(&program.summary.id)
    .bind(program.summary.revision)
    .execute(&pool)
    .await?;
    assert!(store.claim(&admitted.id).await?.is_some());
    store
        .put_checkpoint(
            &admitted.id,
            &lesson_checkpoint_key(&m0[0], "step"),
            &serde_json::json!({"n": 1}),
        )
        .await?;
    store
        .put_checkpoint(
            &admitted.id,
            &lesson_checkpoint_key(&m0[1], "step"),
            &serde_json::json!({"n": 2}),
        )
        .await?;
    store
        .update_staged(&admitted.id, |_| {
            Ok(serde_json::json!({
                "drafts": {
                    m0[0].clone(): {"input_hash": "h0", "candidate": "c0"},
                    m0[1].clone(): {"input_hash": "h1", "candidate": "c1"}
                }
            }))
        })
        .await?;
    store
        .fail(&admitted.id, "generation_failed", "Stopped before reset")
        .await?;

    let res = repo
        .reset_lesson_preparation(&ResetLearningLessonPreparationRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(res.cancelled_job_ids, vec![admitted.id.clone()]);

    let after = store.get(&admitted.id).await?;
    assert_eq!(after.status, JobStatus::Failed);
    assert!(store
        .checkpoint(&admitted.id, &lesson_checkpoint_key(&m0[0], "step"))
        .await?
        .is_none());
    assert!(store
        .checkpoint(&admitted.id, &lesson_checkpoint_key(&m0[1], "step"))
        .await?
        .is_some());
    let drafts = after.staged_result.into_option().unwrap();
    assert!(drafts["drafts"].get(&m0[0]).is_none());
    assert!(drafts["drafts"].get(&m0[1]).is_some());
    Ok(())
}

#[tokio::test]
async fn reset_stops_running_legacy_multi_lesson_job_instead_of_rewriting_in_place() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let store = jobs(&database);
    let repo = LearningCurriculumRepository::new(database.clone());

    let admitted = store
        .submit(&lattice_core::shared::runtime::jobs::NewJob {
            kind: LESSON_PREPARATION.into(),
            subject_id: Some(program.summary.id.clone()),
            operation_id: op_id(),
            payload_hash: "b".repeat(64),
            requested: serde_json::json!({"lessonIds": [m0[0], m0[1]]}),
            progress_total: 2,
            message: "Running".into(),
        })
        .await?;
    sqlx::query(
        "INSERT INTO learning_jobs(job_id,program_id,base_revision_number,content_revision) VALUES(?,?,?,1)",
    )
    .bind(&admitted.id)
    .bind(&program.summary.id)
    .bind(program.summary.revision)
    .execute(&pool)
    .await?;
    assert!(store.claim(&admitted.id).await?.is_some());
    store
        .put_checkpoint(
            &admitted.id,
            &lesson_checkpoint_key(&m0[0], "step"),
            &serde_json::json!({"n": 1}),
        )
        .await?;

    let res = repo
        .reset_lesson_preparation(&ResetLearningLessonPreparationRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(res.cancelled_job_ids, vec![admitted.id.clone()]);
    let after = store.get(&admitted.id).await?;
    assert_eq!(after.status, JobStatus::Cancelled);
    assert_eq!(after.error_code.as_deref(), Some("preparation_reset"));
    assert!(store
        .checkpoints_with_prefix(&admitted.id, "")
        .await?
        .is_empty());
    Ok(())
}

#[tokio::test]
async fn curriculum_revision_numbers_never_collide_across_drafts_corrections_and_reset(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let mut program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let m0 = lesson_ids(&program, 0);
    let m1 = lesson_ids(&program, 1);

    let initial_plan = repo.plan(&program.summary.id).await?;
    let module_id = initial_plan.accepted_revision.unwrap().modules[0]
        .id
        .clone();

    // Create a draft (r2).
    let preview = repo
        .preview(&PreviewLearningCurriculumRevisionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            reason: "Add draft lesson".into(),
            operations: vec![LearningCurriculumOperation::AddLesson {
                module_id,
                after_lesson_id: None,
                lesson: LearningCurriculumLesson {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: "Draft Lesson".into(),
                    objective: "Verify revision numbering.".into(),
                    estimated_minutes: 15,
                    state: LearningCurriculumLessonState::Outline,
                    assessment_started: false,
                    replacement_lesson_id: None,
                },
            }],
        })
        .await?;
    let draft_id = preview.draft_revision.unwrap().id;

    // Publish prepared lesson while draft exists -> allocates MAX+1 (r3).
    let job = repo
        .start_lesson_job(&StartLearningGenerationJobRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: serde_json::json!({"lessonIds": [m0[0]]}).to_string(),
            progress_total: 1,
        })
        .await?;
    assert!(jobs(&database).claim(&job.id).await?.is_some());
    let mut prepared = crate::dto::PreparedLearningLesson {
        verification: None,
        blocks: vec![crate::dto::LearningBlockDto::new(
            crate::dto::LearningBlockKind::Explanation,
            "Verified teaching fixture".into(),
            "A persisted explanation.".into(),
            vec![],
            vec![],
        )],
        questions: vec![],
        keys: vec![],
    };
    prepared.verification = Some(crate::content_verification::tests::attest(
        &m0[0], &prepared,
    ));
    repo.publish_prepared_lessons(
        &job.id,
        program.summary.revision,
        &[(m0[0].clone(), prepared)],
    )
    .await?;

    // Accept the older draft (r2), then reset m0[0] -> allocates MAX+1 (r4), no collision.
    program = LearningRepository::new(database.clone())
        .get(&program.summary.id)
        .await?;
    let accepted = repo
        .accept_revision(&LearningCurriculumRevisionActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            revision_id: draft_id,
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(
        accepted.accepted_revision.as_ref().unwrap().revision_number,
        2
    );

    let reset = repo
        .reset_lesson_preparation(&ResetLearningLessonPreparationRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone()],
            expected_revision: accepted.program_revision,
        })
        .await?;
    let after_reset = repo.plan(&program.summary.id).await?;
    assert_eq!(
        after_reset
            .accepted_revision
            .as_ref()
            .unwrap()
            .revision_number,
        4
    );

    // Next preview allocates r5, and next publish while draft exists allocates r6.
    let next_preview = repo
        .preview(&PreviewLearningCurriculumRevisionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            expected_revision: reset.program_revision,
            reason: "Skip second module lesson".into(),
            operations: vec![LearningCurriculumOperation::SkipLesson {
                lesson_id: m1[0].clone(),
            }],
        })
        .await?;
    assert_eq!(
        next_preview
            .draft_revision
            .as_ref()
            .unwrap()
            .revision_number,
        5
    );
    Ok(())
}

#[tokio::test]
async fn cancelling_eleven_jobs_concurrently_under_heavy_write_load_succeeds_promptly() -> Result<()>
{
    use lattice_core::shared::runtime::jobs::{
        JobContext, JobHandler, JobKindConfig, JobOutcome, JobRuntime, JobStatus, RecoveryPolicy,
    };
    use std::sync::Arc;
    use tokio::sync::{mpsc, Semaphore};

    struct BlockingHandler {
        started: mpsc::UnboundedSender<String>,
        release: Arc<Semaphore>,
    }

    #[async_trait::async_trait]
    impl JobHandler for BlockingHandler {
        async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
            self.started.send(context.id().to_string()).unwrap();
            match context.until_cancelled(self.release.acquire()).await {
                Some(permit) => {
                    permit.unwrap().forget();
                    Ok(JobOutcome::Completed {
                        result_ref: "ok".into(),
                        message: "Done".into(),
                    })
                }
                None => Ok(JobOutcome::Stopped),
            }
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pause-storm.sqlite");
    lattice_core::shared::testing::sqlite::write_migrated(&path).await?;
    let base =
        crate::test_support::file_options(path).busy_timeout(std::time::Duration::from_secs(2));
    let writer_pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(base.clone())
        .await?;
    let reader_pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect_with(base.pragma("query_only", "ON"))
        .await?;
    let database = Database::with_writer_pool(reader_pool, writer_pool);
    let mut program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    // Ensure we have at least 11 outline lessons in one program.
    let plan = repo.plan(&program.summary.id).await?;
    let module_id = plan.accepted_revision.unwrap().modules[0].id.clone();
    let existing_count = lesson_ids(&program, 0).len();
    if existing_count < 11 {
        let ops: Vec<_> = (existing_count..11)
            .map(|i| LearningCurriculumOperation::AddLesson {
                module_id: module_id.clone(),
                after_lesson_id: None,
                lesson: LearningCurriculumLesson {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: format!("Pause lesson {i}"),
                    objective: "Verify pause concurrency".into(),
                    estimated_minutes: 10,
                    state: LearningCurriculumLessonState::Outline,
                    assessment_started: false,
                    replacement_lesson_id: None,
                },
            })
            .collect();
        let preview = repo
            .preview(&PreviewLearningCurriculumRevisionRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                expected_revision: program.summary.revision,
                reason: "Add lessons for pause stress test".into(),
                operations: ops,
            })
            .await?;
        let draft = preview.draft_revision.unwrap();
        let _ = repo
            .accept_revision(&LearningCurriculumRevisionActionRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                revision_id: draft.id,
                expected_revision: program.summary.revision,
            })
            .await?;
        program = LearningRepository::new(database.clone())
            .get(&program.summary.id)
            .await?;
    }
    let target_lessons: Vec<String> = lesson_ids(&program, 0).into_iter().take(11).collect();
    assert_eq!(target_lessons.len(), 11);

    let (started_tx, mut started_rx) = mpsc::unbounded_channel();
    let release = Arc::new(Semaphore::new(0));
    let runtime =
        JobRuntime::with_poll_interval(database.clone(), std::time::Duration::from_millis(25));
    runtime
        .register(
            LESSON_PREPARATION,
            Arc::new(BlockingHandler {
                started: started_tx,
                release: Arc::clone(&release),
            }),
            JobKindConfig::new(RecoveryPolicy::Requeue).concurrency(12),
        )
        .await?;

    let mut job_ids = Vec::new();
    for lesson_id in &target_lessons {
        let job = repo
            .start_lesson_job(&StartLearningGenerationJobRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                expected_revision: program.summary.revision,
                kind: LearningGenerationJobKind::LessonPreparation,
                request_json: serde_json::json!({"lessonIds": [lesson_id]}).to_string(),
                progress_total: 1,
            })
            .await?;
        runtime.submitted(&job.id).await;
        job_ids.push(job.id);
    }
    for _ in 0..11 {
        tokio::time::timeout(std::time::Duration::from_secs(2), started_rx.recv())
            .await
            .expect("worker failed to start")
            .unwrap();
    }

    // Save a checkpoint + large staged_result_json on each running job before pausing.
    let large_staged = "s".repeat(128 * 1024);
    for (lesson_id, job_id) in target_lessons.iter().zip(&job_ids) {
        repo.save_lesson_checkpoint(
            job_id,
            lesson_id,
            "draft",
            serde_json::json!({"step": 1, "lesson": lesson_id}),
        )
        .await?;
        assert!(
            jobs(&database)
                .update_staged(job_id, {
                    let large_staged = large_staged.clone();
                    move |_| Ok(serde_json::json!({"draft": large_staged}))
                })
                .await?
        );
    }

    // Hold the writer lock briefly while queuing 12 background standard writes AND UI list polls.
    let active_holder = database.begin_write().await.unwrap();
    let mut bg_writers = Vec::new();
    for i in 0..12 {
        let repo = LearningCurriculumRepository::new(database.clone());
        let job_id = job_ids[i % job_ids.len()].clone();
        let lesson_id = target_lessons[i % target_lessons.len()].clone();
        bg_writers.push(tokio::spawn(async move {
            let _ = repo
                .save_lesson_checkpoint(&job_id, &lesson_id, "late", serde_json::json!({"n": i}))
                .await;
        }));
        tokio::task::yield_now().await;
    }
    let readers: Vec<_> = (0..6)
        .map(|_| {
            let repo = LearningCurriculumRepository::new(database.clone());
            let pid = program.summary.id.clone();
            tokio::spawn(async move { repo.jobs(&pid).await })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    // Mimic 11 concurrent Control Center cancel_learning_generation_job calls.
    let cancels: Vec<_> = job_ids
        .iter()
        .map(|job_id| {
            let repo = LearningCurriculumRepository::new(database.clone());
            let runtime = Arc::clone(&runtime);
            let req = LearningGenerationJobActionRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                job_id: job_id.clone(),
                expected_revision: program.summary.revision,
            };
            tokio::spawn(async move {
                runtime.begin_cancel(&req.job_id);
                match repo.cancel_job(&req).await {
                    Ok(job) => {
                        runtime.finish_cancel(&job.id).await;
                        Ok(job)
                    }
                    Err(e) => {
                        runtime.abort_cancel(&req.job_id);
                        Err(e)
                    }
                }
            })
        })
        .collect();

    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    active_holder.commit().await.unwrap();

    for handle in cancels {
        let cancelled = tokio::time::timeout(std::time::Duration::from_secs(3), handle)
            .await
            .expect("cancel_job stalled under write load")
            .unwrap()?;
        assert_eq!(cancelled.status, LearningGenerationJobStatus::Cancelled);
    }
    for reader in readers {
        let listed = reader.await.unwrap()?;
        assert_eq!(listed.len(), 11);
    }
    for bg in bg_writers {
        bg.await.unwrap();
    }

    // Verify zero zombie jobs and preserved pre-cancel checkpoints.
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    for (lesson_id, job_id) in target_lessons.iter().zip(&job_ids) {
        let final_job = repo.job(job_id).await?;
        assert_eq!(final_job.status, LearningGenerationJobStatus::Cancelled);
        assert_eq!(
            jobs(&database).get_summary(job_id).await?.status,
            JobStatus::Cancelled
        );
        let saved = repo.lesson_checkpoint(job_id, lesson_id, "draft").await?;
        assert_eq!(
            saved,
            Some(serde_json::json!({"step": 1, "lesson": lesson_id}))
        );
    }
    Ok(())
}

#[tokio::test]
async fn prioritize_job_lowers_rank_below_min_and_is_idempotent() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = three_module_program(&database).await?;
    let m0 = lesson_ids(&program, 0);
    let m1 = lesson_ids(&program, 1);
    let repo = LearningCurriculumRepository::new(database.clone());

    let queued = repo
        .start_selected_lesson_jobs(&StartLearningLessonsJobsRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            lesson_ids: vec![m0[0].clone(), m0[1].clone(), m1[0].clone()],
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(queued[0].rank, Some(0));
    assert_eq!(queued[1].rank, Some(1));
    assert_eq!(queued[2].rank, Some(2));

    let op = op_id();
    let prioritized = repo
        .prioritize_job(&LearningGenerationJobActionRequestDto {
            operation_id: op.clone(),
            program_id: program.summary.id.clone(),
            job_id: queued[2].id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(prioritized.rank, Some(-1));

    // Replaying with same operation_id is idempotent.
    let replayed = repo
        .prioritize_job(&LearningGenerationJobActionRequestDto {
            operation_id: op,
            program_id: program.summary.id.clone(),
            job_id: queued[2].id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(replayed.rank, Some(-1));

    // Calling again with a new operation_id when already strictly minimum does not drift rank.
    let already_first = repo
        .prioritize_job(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: queued[2].id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(already_first.rank, Some(-1));

    // Prioritizing a running job is an idempotent no-op.
    assert!(jobs(&database).claim(&queued[0].id).await?.is_some());
    let running_noop = repo
        .prioritize_job(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: queued[0].id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(running_noop.status, LearningGenerationJobStatus::Running);
    assert_eq!(running_noop.rank, Some(0));

    // Prioritizing a cancelled job fails.
    repo.cancel_job(&LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: queued[1].id.clone(),
        expected_revision: program.summary.revision,
    })
    .await?;
    let cancelled_err = repo
        .prioritize_job(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: queued[1].id.clone(),
            expected_revision: program.summary.revision,
        })
        .await
        .unwrap_err();
    assert!(matches!(cancelled_err, AppError::InvalidState(_)));
    Ok(())
}

#[tokio::test]
async fn preflight_cancel_rejects_invalid_requests_and_accepts_active_job() -> Result<()> {
    use crate::planning::curriculum_repository::CancelPreflight;
    use lattice_core::shared::runtime::jobs::{
        JobContext, JobHandler, JobKindConfig, JobOutcome, JobRuntime, JobStatus, RecoveryPolicy,
    };
    use std::sync::Arc;
    use tokio::sync::{mpsc, Notify};

    struct SelectableHandler {
        started: mpsc::UnboundedSender<String>,
        finish_id: String,
        hold: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl JobHandler for SelectableHandler {
        async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
            if context.id() == self.finish_id {
                self.started.send(context.id().to_string()).unwrap();
                return Ok(JobOutcome::Completed {
                    result_ref: "ok".into(),
                    message: "Done".into(),
                });
            }
            self.started.send(context.id().to_string()).unwrap();
            match context.until_cancelled(self.hold.notified()).await {
                Some(()) => Ok(JobOutcome::Completed {
                    result_ref: "ok".into(),
                    message: "Done".into(),
                }),
                None => Ok(JobOutcome::Stopped),
            }
        }
    }

    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let mut program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database.clone());
    let plan = repo.plan(&program.summary.id).await?;
    let module_id = plan.accepted_revision.unwrap().modules[0].id.clone();
    let existing = lesson_ids(&program, 0).len();
    if existing < 3 {
        let ops: Vec<_> = (existing..3)
            .map(|i| LearningCurriculumOperation::AddLesson {
                module_id: module_id.clone(),
                after_lesson_id: None,
                lesson: LearningCurriculumLesson {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: format!("Batch lesson {i}"),
                    objective: "Test preflight".into(),
                    estimated_minutes: 10,
                    state: LearningCurriculumLessonState::Outline,
                    assessment_started: false,
                    replacement_lesson_id: None,
                },
            })
            .collect();
        let preview = repo
            .preview(&PreviewLearningCurriculumRevisionRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                expected_revision: program.summary.revision,
                reason: "Ensure 3 lessons".into(),
                operations: ops,
            })
            .await?;
        let _ = repo
            .accept_revision(&LearningCurriculumRevisionActionRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                revision_id: preview.draft_revision.unwrap().id,
                expected_revision: program.summary.revision,
            })
            .await?;
        program = LearningRepository::new(database.clone())
            .get(&program.summary.id)
            .await?;
    }
    let lessons: Vec<String> = lesson_ids(&program, 0).into_iter().take(2).collect();
    let mut job_ids = Vec::new();
    for lesson_id in &lessons {
        let job = repo
            .start_lesson_job(&StartLearningGenerationJobRequestDto {
                operation_id: op_id(),
                program_id: program.summary.id.clone(),
                expected_revision: program.summary.revision,
                kind: LearningGenerationJobKind::LessonPreparation,
                request_json: serde_json::json!({"lessonIds": [lesson_id]}).to_string(),
                progress_total: 1,
            })
            .await?;
        job_ids.push(job.id);
    }

    let (started_tx, mut started_rx) = mpsc::unbounded_channel();
    let hold = Arc::new(Notify::new());
    let runtime =
        JobRuntime::with_poll_interval(database.clone(), std::time::Duration::from_millis(25));
    runtime
        .register(
            LESSON_PREPARATION,
            Arc::new(SelectableHandler {
                started: started_tx,
                finish_id: job_ids[1].clone(),
                hold: Arc::clone(&hold),
            }),
            JobKindConfig::new(RecoveryPolicy::Interrupt).concurrency(4),
        )
        .await?;
    for id in &job_ids {
        runtime.submitted(id).await;
    }
    for _ in 0..2 {
        started_rx.recv().await.unwrap();
    }
    // Wait until job_ids[1] transitions to Completed concurrently.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while jobs(&database).get_summary(&job_ids[1]).await?.status != JobStatus::Completed {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Ok::<_, AppError>(())
    })
    .await
    .unwrap()?;

    // Preflight rejects bad op_id, stale revision, wrong program, and completed job.
    assert!(repo
        .preflight_cancel(&LearningGenerationJobActionRequestDto {
            operation_id: "bad".into(),
            program_id: program.summary.id.clone(),
            job_id: job_ids[0].clone(),
            expected_revision: program.summary.revision,
        })
        .await
        .is_err());
    assert!(repo
        .preflight_cancel(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: job_ids[0].clone(),
            expected_revision: program.summary.revision + 5,
        })
        .await
        .is_err());
    assert!(repo
        .preflight_cancel(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: uuid::Uuid::new_v4().to_string(),
            job_id: job_ids[0].clone(),
            expected_revision: program.summary.revision,
        })
        .await
        .is_err());
    assert!(repo
        .preflight_cancel(&LearningGenerationJobActionRequestDto {
            operation_id: op_id(),
            program_id: program.summary.id.clone(),
            job_id: job_ids[1].clone(),
            expected_revision: program.summary.revision,
        })
        .await
        .is_err());
    let req = LearningGenerationJobActionRequestDto {
        operation_id: op_id(),
        program_id: program.summary.id.clone(),
        job_id: job_ids[0].clone(),
        expected_revision: program.summary.revision,
    };
    assert!(matches!(
        repo.preflight_cancel(&req).await?,
        CancelPreflight::Proceed
    ));

    runtime.begin_cancel(&job_ids[0]);
    let cancelled = repo.cancel_job(&req).await?;
    runtime.finish_cancel(&job_ids[0]).await;
    assert_eq!(cancelled.status, LearningGenerationJobStatus::Cancelled);
    assert!(matches!(
        repo.preflight_cancel(&req).await?,
        CancelPreflight::Replayed(job) if job.status == LearningGenerationJobStatus::Cancelled
    ));
    Ok(())
}
