use super::*;
use crate::dto::LearningPreparation;
use crate::{
    curriculum::LearningGenerationJobStatus as Status,
    curriculum_repository::{lesson_job_config, LESSON_PREPARATION},
    lesson_drafts,
    plan_dto::LearningGenerationJobActionRequestDto,
};
use lattice_core::shared::error::ErrorClass;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobStore, RecoveryPolicy};
use serde_json::json;

/// Records an outage the way the runtime does after a failed attempt.
async fn defer(db: &Database, id: &str, error: AppError) -> Result<()> {
    let store = JobStore::new(db.clone());
    let job = store.get(id).await?;
    let JobFailure::Defer(deferral) = lesson_failure(&job, &error) else {
        panic!("an outage is deferred, not failed");
    };
    store
        .defer(id, &deferral, lesson_job_config().backoff)
        .await?;
    Ok(())
}

#[tokio::test]
async fn worker_defers_outages_but_preserves_terminal_validation_errors() {
    for (error, expected) in [
        (AppError::Network("connection lost".into()), Status::Pending),
        (
            AppError::ServiceNotAvailable("provider unavailable".into()),
            Status::Pending,
        ),
        (
            AppError::RateLimitExceeded("provider busy".into()),
            Status::Pending,
        ),
        (
            AppError::InvalidInput("invalid reference".into()),
            Status::Failed,
        ),
    ] {
        let pool = crate::tests::pool().await.unwrap();
        let db = Database::new(pool.clone());
        let (repo, job) = repository_tests::queued_job(&db).await;
        let worker = LessonGenerationWorker {
            course_setups: Default::default(),
            runtimes: crate::embedded_runtime::BuiltinRuntimes::for_tests(),
            database: db.clone(),
            load_llm: Arc::new(|| {
                Box::pin(async { panic!("Reference refresh must finish first") })
            }),
            courses: None,
            refresh_sources: Arc::new(move |_| {
                let error = error.clone();
                Box::pin(async move { Err(error) })
            }),
            research_web: None,
            verifier: None,
        };
        run_attempt(worker, &job.id).await.unwrap();
        let stopped = repo.job(&job.id).await.unwrap();
        assert_eq!(stopped.status, expected);
        assert!(stopped.result_id.is_none());
        if expected == Status::Pending {
            assert!(stopped.finished_at.is_none());
            assert!(stopped.error.unwrap().contains("retries automatically"));
            // An immediate refresh failure can precede the first progress
            // heartbeat. An absent snapshot is valid; a running model is not.
            assert!(stopped
                .activity
                .is_none_or(|activity| !activity.model_running));
            assert!(
                JobStore::new(db.clone())
                    .claim(&job.id)
                    .await
                    .unwrap()
                    .is_none(),
                "Do not hot-loop during backoff"
            );
        }
    }
}

/// A lesson waiting on a busy database said the model service had failed.
#[tokio::test]
async fn a_busy_database_is_waited_out_and_never_blamed_on_the_model() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (_, job) = repository_tests::queued_job(&db).await;
    let job = JobStore::new(db).get(&job.id).await.unwrap();
    for busy in [
        AppError::from(sqlx::Error::PoolTimedOut),
        AppError::DatabaseBusy("error returned from database: (code: 5) database is locked".into()),
    ] {
        assert_eq!(ErrorClass::of(&busy), ErrorClass::Outage, "{busy}");
        let JobFailure::Defer(deferral) = lesson_failure(&job, &busy) else {
            panic!("a busy database is deferred, not failed");
        };
        assert!(
            !deferral.progress_message.contains("model service"),
            "{}",
            deferral.progress_message
        );
    }
}

#[tokio::test]
async fn a_website_status_defers_only_when_a_retry_can_change_it() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (_, job) = repository_tests::queued_job(&db).await;
    let job = JobStore::new(db).get(&job.id).await.unwrap();

    let busy = AppError::HttpStatus {
        status: 503,
        message: "HTTP 503 Service Unavailable fetching https://example.org/a".into(),
    };
    let JobFailure::Defer(deferral) = lesson_failure(&job, &busy) else {
        panic!("a busy website is deferred, not failed");
    };
    assert_eq!(
        deferral.progress_message,
        "A website is busy; saved work will resume automatically"
    );

    let gone = AppError::HttpStatus {
        status: 404,
        message: "HTTP 404 Not Found fetching https://example.org/a".into(),
    };
    let JobFailure::Fail { code, message } = lesson_failure(&job, &gone) else {
        panic!("a missing page is failed, not deferred");
    };
    assert_eq!(code, "generation_failed");
    assert_eq!(message, "HTTP 404 Not Found fetching https://example.org/a");
}

#[tokio::test]
async fn outage_schedule_and_checkpoints_survive_reopen_and_cancellation_wins() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("reconnect.sqlite");
    lattice_core::shared::testing::sqlite::write_migrated(&path).await?;
    let options = crate::test_support::file_options(path);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options.clone())
        .await?;
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job(&db).await;
    let program = LearningRepository::new(db.clone())
        .get(&job.program_id)
        .await?;
    let lesson_id = &program.modules[0].lessons[0].id;
    assert!(JobStore::new(db.clone()).claim(&job.id).await?.is_some());
    lesson_drafts::run(&db, &repo, &job.id, lesson_id, async {
        lesson_drafts::resume("fixture-inputs".into()).await?;
        lesson_drafts::save("saved candidate").await?;
        lesson_drafts::record_checkpoint("fixture-comparison", json!({"complete": true})).await
    })
    .await?;
    defer(
        &db,
        &job.id,
        AppError::ServiceNotAvailable("fixture server failure".into()),
    )
    .await?;
    drop(repo);
    db.close().await;

    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let db = Database::new(pool.clone());
    let repo = LearningCurriculumRepository::new(db.clone());
    JobStore::new(db.clone())
        .recover(LESSON_PREPARATION, RecoveryPolicy::Requeue)
        .await?;
    assert_eq!(repo.job(&job.id).await?.status, Status::Pending);
    assert!(!JobStore::new(db.clone())
        .due(LESSON_PREPARATION)
        .await?
        .iter()
        .any(|pending| pending.id == job.id));
    assert!(JobStore::new(db.clone()).claim(&job.id).await?.is_none());
    // Advance only this test database's delivery schedule, without wall-clock waits.
    sqlx::query("UPDATE jobs SET retry_not_before=0 WHERE id=?")
        .bind(&job.id)
        .execute(&pool)
        .await?;
    assert!(JobStore::new(db.clone())
        .due(LESSON_PREPARATION)
        .await?
        .iter()
        .any(|pending| pending.id == job.id));
    let store = JobStore::new(db.clone());
    let (a, b) = tokio::join!(store.claim(&job.id), store.claim(&job.id));
    assert_ne!(
        a?.is_some(),
        b?.is_some(),
        "One durable job must have one owner"
    );
    assert!(repo.job(&job.id).await?.error.is_none());
    assert_eq!(
        repo.lesson_draft(&job.id, lesson_id)
            .await?
            .unwrap()
            .candidate,
        "saved candidate"
    );
    assert_eq!(
        repo.lesson_checkpoint(&job.id, lesson_id, "fixture-comparison")
            .await?,
        Some(json!({"complete":true}))
    );
    assert_eq!(
        LearningRepository::new(db.clone())
            .get(&job.program_id)
            .await?
            .modules[0]
            .lessons[0]
            .preparation,
        LearningPreparation::Outline
    );

    // Repeated outages never turn into a content failure or exhaust a job budget.
    for _ in 0..7 {
        defer(
            &db,
            &job.id,
            AppError::ServiceNotAvailable("fixture server failure".into()),
        )
        .await?;
        assert_eq!(repo.job(&job.id).await?.status, Status::Pending);
        sqlx::query("UPDATE jobs SET retry_not_before=0 WHERE id=?")
            .bind(&job.id)
            .execute(&pool)
            .await?;
        assert!(JobStore::new(db.clone()).claim(&job.id).await?.is_some());
    }
    defer(
        &db,
        &job.id,
        AppError::ServiceNotAvailable("fixture server failure".into()),
    )
    .await?;
    repo.cancel_job(&LearningGenerationJobActionRequestDto {
        operation_id: uuid::Uuid::new_v4().to_string(),
        program_id: job.program_id.clone(),
        job_id: job.id.clone(),
        expected_revision: program.summary.revision,
    })
    .await?;
    defer(
        &db,
        &job.id,
        AppError::ServiceNotAvailable("fixture server failure".into()),
    )
    .await?;
    JobStore::new(db.clone())
        .recover(LESSON_PREPARATION, RecoveryPolicy::Requeue)
        .await?;
    assert_eq!(repo.job(&job.id).await?.status, Status::Cancelled);
    assert!(JobStore::new(db.clone()).claim(&job.id).await?.is_none());
    db.close().await;
    Ok(())
}

struct OfflineModel;
#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for OfflineModel {
    async fn is_ready(&self) -> Result<bool> {
        Ok(false)
    }

    async fn complete(
        &self,
        _: &lattice_core::application::ports::llm_port::CompletionRequest,
    ) -> Result<lattice_core::application::ports::llm_port::CompletionResponse> {
        Err(AppError::Network("fixture connection interrupted".into()))
    }
}

impl lattice_core::application::ports::ModelCapabilities for OfflineModel {
    fn model_name(&self) -> &str {
        "offline-fixture"
    }

    fn max_context_tokens(&self) -> usize {
        32000
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for OfflineModel {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for OfflineModel {}

impl lattice_core::application::ports::PromptCacheControl for OfflineModel {}

#[tokio::test]
async fn fidelity_propagates_connection_loss_without_creating_a_factual_finding() {
    let fixture = json!({"units":[{
        "index":0,"kind":"teaching",
        "passages":[{"id":"p0","field":"/body","text":"The measured value is 12."}],
        "claims":[{"id":"c0","statement":"The measured value is roughly twelve."}]
    }],"judged":["p0"]});
    let result = crate::content_verification::live_fidelity_fixture(&OfflineModel, &fixture).await;
    assert!(matches!(result, Err(AppError::Network(_))));
}

#[tokio::test]
async fn source_limit_failure_retries_after_restart_without_losing_saved_checks() -> Result<()> {
    use crate::{dto::*, source_library::*};
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("source-recovery.sqlite");
    lattice_core::shared::testing::sqlite::write_migrated(&path).await?;
    let options = crate::test_support::file_options(path);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options.clone())
        .await?;
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job(&db).await;
    let program = LearningRepository::new(db.clone())
        .get(&job.program_id)
        .await?;
    let lesson_id = program.modules[0].lessons[0].id.clone();
    let library = LearningSourceLibraryRepository::new(db.clone());
    for index in 1..100 {
        library
            .add(
                crate::source_library::NewLearningSource {
                    operation_id: &uuid::Uuid::new_v4().to_string(),
                    source_id: &uuid::Uuid::new_v4().to_string(),
                    version_id: &uuid::Uuid::new_v4().to_string(),
                    program_id: &job.program_id,
                    kind: LearningSourceKind::Pasted,
                    operation_kind: "add_text",
                    origin: "Fixture reference",
                    requested_url: None,
                    freshness: LearningSourcePolicy::Fixed,
                },
                CapturedLearningSource {
                    title: format!("Reference {index}"),
                    publisher: None,
                    requested_url: None,
                    resolved_url: None,
                    text: format!("Saved reference {index} with complete text."),
                    truncated: false,
                    extraction_version: "fixture".into(),
                    signals: crate::references::trust::capture::not_extracted("test fixture"),
                },
                format!("capture-{index}"),
            )
            .await?;
    }
    assert!(JobStore::new(db.clone()).claim(&job.id).await?.is_some());
    lesson_drafts::run(&db, &repo, &job.id, &lesson_id, async {
        lesson_drafts::resume("unchanged-inputs".into()).await?;
        lesson_drafts::save("Saved exact candidate").await?;
        lesson_drafts::record_checkpoint(
            "completed-claim",
            json!({"claim":"unchanged","result":"supported","evidence":"saved exact passage"}),
        )
        .await
    })
    .await?;
    JobStore::new(db.clone())
        .fail(
            &job.id,
            "generation_failed",
            "A learning program can contain at most 100 sources.",
        )
        .await?;
    drop(library);
    drop(repo);
    db.close().await;
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let db = Database::new(pool.clone());
    let repo = LearningCurriculumRepository::new(db.clone());
    let retry = repo
        .retry_job(&LearningGenerationJobActionRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: job.program_id.clone(),
            job_id: job.id.clone(),
            expected_revision: program.summary.revision,
        })
        .await?;
    assert_eq!(retry.status, Status::Pending);
    assert!(retry.error.is_none());
    assert_eq!(
        repo.lesson_draft(&retry.id, &lesson_id)
            .await?
            .unwrap()
            .candidate,
        "Saved exact candidate"
    );
    assert_eq!(
        repo.lesson_checkpoint(&retry.id, &lesson_id, "completed-claim")
            .await?,
        repo.lesson_checkpoint(&job.id, &lesson_id, "completed-claim")
            .await?
    );
    let library = LearningSourceLibraryRepository::new(db.clone());
    let source = uuid::Uuid::new_v4().to_string();
    let version = uuid::Uuid::new_v4().to_string();
    library
        .preflight_new_source(&job.program_id, &source, &version)
        .await?;
    library
        .add(
            crate::source_library::NewLearningSource {
                operation_id: &uuid::Uuid::new_v4().to_string(),
                source_id: &source,
                version_id: &version,
                program_id: &job.program_id,
                kind: LearningSourceKind::Pasted,
                operation_kind: "add_text",
                origin: "New evidence",
                requested_url: None,
                freshness: LearningSourcePolicy::Fixed,
            },
            CapturedLearningSource {
                title: "New evidence".into(),
                publisher: None,
                requested_url: None,
                resolved_url: None,
                text: "The next needed source can be saved after recovery.".into(),
                truncated: false,
                extraction_version: "fixture".into(),
                signals: crate::references::trust::capture::not_extracted("test fixture"),
            },
            "new-evidence".into(),
        )
        .await?;
    assert_eq!(
        LearningRepository::new(db.clone())
            .verification_sources(&job.program_id)
            .await?
            .len(),
        101
    );
    assert!(JobStore::new(db.clone()).claim(&retry.id).await?.is_some());
    assert!(repo.job_content_is_current(&retry.id).await?);
    db.close().await;
    Ok(())
}

/// A Learning model that is only a window: a refused job never calls it.
struct Window(usize);

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Window {
    async fn complete(
        &self,
        _request: &lattice_core::application::ports::llm_port::CompletionRequest,
    ) -> Result<lattice_core::application::ports::llm_port::CompletionResponse> {
        unreachable!("a refused job makes no model call")
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Window {
    fn model_name(&self) -> &str {
        "Ornith-1.5-9B"
    }

    fn max_context_tokens(&self) -> usize {
        self.0
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Window {}

impl lattice_core::application::ports::BackendTelemetry for Window {}

impl lattice_core::application::ports::PromptCacheControl for Window {}

/// Runs the queued lesson job once with `load_llm`, and returns it settled.
async fn run_with_model(load_llm: super::ModelLoader) -> crate::curriculum::LearningGenerationJob {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job(&db).await;
    let worker = LessonGenerationWorker {
        course_setups: Default::default(),
        runtimes: crate::embedded_runtime::BuiltinRuntimes::for_tests(),
        database: db.clone(),
        load_llm,
        courses: None,
        refresh_sources: Arc::new(|_| Box::pin(async { Ok(()) })),
        research_web: None,
        verifier: None,
    };
    run_attempt(worker, &job.id).await.unwrap();
    repo.job(&job.id).await.unwrap()
}

#[tokio::test]
async fn a_lesson_job_with_no_learning_model_fails_once_with_the_fix() {
    let settled = run_with_model(Arc::new(|| {
        Box::pin(async {
            let unset = lattice_core::application::contracts::settings::LLMSettingsDto::default();
            lattice_core::application::services::chat_model_resolution::resolve_learning(&unset)
                .map(|_| unreachable!("no Learning model is set"))
        })
    }))
    .await;

    assert_eq!(settled.status, Status::Failed, "a refusal is not retried");
    assert!(settled.finished_at.is_some());
    assert!(
        settled
            .error
            .as_deref()
            .is_some_and(|error| error.contains("No Learning model is set")),
        "{:?}",
        settled.error
    );
}

#[tokio::test]
async fn a_learning_model_too_small_for_a_lesson_fails_once_before_any_model_call() {
    let settled = run_with_model(Arc::new(|| {
        Box::pin(async { Ok(pinned_for_test(Arc::new(Window(8_704)))) })
    }))
    .await;

    let needed = crate::model_requirements::lesson_preparation()
        .min_context_tokens
        .unwrap();
    assert_eq!(settled.status, Status::Failed, "a refusal is not retried");
    let error = settled.error.unwrap_or_default();
    assert!(
        error.contains(&format!(
            "needs a context window of at least {needed} tokens"
        )) && error.contains("Your Learning model, Ornith-1.5-9B, has a 8704-token window"),
        "{error}"
    );
}

#[tokio::test]
async fn a_learning_model_refused_for_memory_fails_once_naming_what_holds_it() {
    // The refusal the instance pool gives when the Learning model's server
    // does not fit beside work that is running.
    const REFUSAL: &str = "Can't load Qwen3.5-27B as the Learning model: it needs 17.2 GB \
        (15.9 GB weights + 1.3 GB context at 20,480 tokens) and 6.1 GB is free. \
        Ornith-1.5-9B (5.5 GB) is answering in 'Research notes'. Wait for them to finish, \
        stop them, or use Ornith-1.5-9B as the Learning model.";
    let settled = run_with_model(Arc::new(|| {
        Box::pin(async { Err(AppError::ModelLoadFailed(REFUSAL.into())) })
    }))
    .await;

    assert_eq!(settled.status, Status::Failed, "a refusal is not retried");
    assert!(settled.finished_at.is_some());
    assert_eq!(settled.error.as_deref(), Some(REFUSAL), "shown as written");
}

#[tokio::test]
async fn a_lesson_job_fails_once_when_the_bundled_server_cannot_start() {
    use lattice_core::shared::error::server_cannot_start;
    let settled = run_with_model(Arc::new(|| {
        Box::pin(async { Err(server_cannot_start("llama-server.exe was not found")) })
    }))
    .await;

    assert_eq!(
        settled.status,
        Status::Failed,
        "waiting does not fix an install"
    );
    assert!(settled.finished_at.is_some());
    let error = settled.error.unwrap_or_default();
    assert!(
        error.contains(
            "The model server could not start: llama-server.exe was not found. \
             Reinstall Lattice, or choose another model in Settings."
        ),
        "{error}"
    );
}

#[tokio::test]
async fn a_lesson_job_waits_for_a_server_that_is_still_starting() {
    let settled = run_with_model(Arc::new(|| {
        Box::pin(async {
            Err(AppError::ServiceNotAvailable(
                "llama-server is still starting".into(),
            ))
        })
    }))
    .await;

    assert_eq!(settled.status, Status::Pending);
    assert!(settled.finished_at.is_none());
    assert!(settled
        .error
        .unwrap_or_default()
        .contains("retries automatically"));
}

#[tokio::test]
async fn a_lesson_job_for_a_course_without_sources_asks_for_them_in_plain_words() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job_without_sources(&db).await;
    let worker = LessonGenerationWorker {
        course_setups: Default::default(),
        runtimes: crate::embedded_runtime::BuiltinRuntimes::for_tests(),
        database: db.clone(),
        load_llm: Arc::new(|| Box::pin(async { panic!("refused before the model loads") })),
        courses: None,
        refresh_sources: Arc::new(|_| Box::pin(async { Ok(()) })),
        research_web: None,
        verifier: None,
    };
    run_attempt(worker, &job.id).await.unwrap();

    let settled = repo.job(&job.id).await.unwrap();
    assert_eq!(settled.status, Status::Failed);
    let error = settled.error.unwrap_or_default();
    assert!(
        error.contains("Add reference material in Sources before preparing a lesson."),
        "{error}"
    );
    assert!(!error.contains("MVP"), "{error}");
}

#[tokio::test]
async fn a_failed_lesson_job_records_the_code_of_its_error() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job_without_sources(&db).await;
    let worker = LessonGenerationWorker {
        course_setups: Default::default(),
        runtimes: crate::embedded_runtime::BuiltinRuntimes::for_tests(),
        database: db.clone(),
        load_llm: Arc::new(|| Box::pin(async { panic!("refused before the model loads") })),
        courses: None,
        refresh_sources: Arc::new(|_| Box::pin(async { Ok(()) })),
        research_web: None,
        verifier: None,
    };
    run_attempt(worker, &job.id).await.unwrap();

    let settled = repo.job(&job.id).await.unwrap();
    assert_eq!(settled.status, Status::Failed);
    assert_eq!(
        settled.error_code,
        Some(lattice_core::shared::ipc::ErrorCode::InvalidInput)
    );
}

#[tokio::test]
async fn a_lesson_job_waiting_out_an_outage_records_the_code_of_its_cause() {
    use lattice_core::shared::ipc::ErrorCode;
    for (error, expected) in [
        (
            AppError::Network("connection lost".into()),
            ErrorCode::NetworkError,
        ),
        (
            AppError::RateLimitExceeded("provider busy".into()),
            ErrorCode::RateLimitExceeded,
        ),
        (
            AppError::ServiceNotAvailable("provider unavailable".into()),
            ErrorCode::ServiceNotAvailable,
        ),
    ] {
        let pool = crate::tests::pool().await.unwrap();
        let db = Database::new(pool.clone());
        let (repo, job) = repository_tests::queued_job(&db).await;
        let worker = LessonGenerationWorker {
            course_setups: Default::default(),
            runtimes: crate::embedded_runtime::BuiltinRuntimes::for_tests(),
            database: db.clone(),
            load_llm: Arc::new(|| {
                Box::pin(async { panic!("Reference refresh must finish first") })
            }),
            courses: None,
            refresh_sources: Arc::new(move |_| {
                let error = error.clone();
                Box::pin(async move { Err(error) })
            }),
            research_web: None,
            verifier: None,
        };
        run_attempt(worker, &job.id).await.unwrap();

        let waiting = repo.job(&job.id).await.unwrap();
        assert_eq!(waiting.status, Status::Pending);
        assert_eq!(waiting.error_code, Some(expected));
    }
}

#[tokio::test]
async fn a_job_stored_without_a_code_reads_null() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (repo, job) = repository_tests::queued_job(&db).await;
    assert_eq!(repo.job(&job.id).await.unwrap().error_code, None);

    sqlx::query("UPDATE jobs SET status='failed',finished_at=1,error_code='generation_failed',error_message='old failure' WHERE id=?")
        .bind(&job.id)
        .execute(&pool)
        .await
        .unwrap();
    let old = repo.job(&job.id).await.unwrap();
    assert_eq!(old.error.as_deref(), Some("old failure"));
    assert_eq!(old.error_code, None);
}

#[tokio::test]
async fn a_deferred_lesson_says_what_it_waits_on() {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let (_, job) = repository_tests::queued_job(&db).await;
    let job = JobStore::new(db).get(&job.id).await.unwrap();
    for (error, code, progress) in [
        (
            AppError::DatabaseBusy(
                "error returned from database: (code: 5) database is locked".into(),
            ),
            "temporarily_unavailable",
            "Another task is using the database; preparation will retry automatically",
        ),
        (
            AppError::Network("connection lost".into()),
            "temporarily_unavailable",
            "Connection interrupted; saved work will resume automatically",
        ),
        (
            AppError::RateLimitExceeded("provider busy".into()),
            "temporarily_unavailable",
            "The model service is rate limiting requests; preparation will retry automatically",
        ),
    ] {
        let JobFailure::Defer(deferral) = lesson_failure(&job, &error) else {
            panic!("{error} is deferred, not failed");
        };
        assert_eq!(deferral.code, code, "{error}");
        assert_eq!(deferral.progress_message, progress, "{error}");
    }
}
