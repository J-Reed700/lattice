use super::*;
use lattice_core::shared::error::AppError;
use serde_json::{json, Value};

/// A claimed lesson preparation job: its database, repository, id and lesson.
pub(crate) async fn lesson_job() -> Result<(
    Database,
    crate::curriculum_repository::LearningCurriculumRepository,
    String,
    String,
)> {
    use crate::{
        curriculum::LearningGenerationJobKind, curriculum_repository::LearningCurriculumRepository,
        dto::AcceptLearningProgramRequestDto, plan_dto::StartLearningGenerationJobRequestDto,
        repository::LearningRepository,
    };
    use lattice_core::shared::runtime::jobs::JobStore;
    let pool = crate::tests::pool().await?;
    let db = Database::new(pool.clone());
    let programs = LearningRepository::new(db.clone());
    let program = crate::tests::fixture();
    programs.create(&program).await?;
    programs
        .accept(&AcceptLearningProgramRequestDto {
            program_id: program.summary.id.clone(),
            expected_revision: 0,
            title: program.summary.title.clone(),
        })
        .await?;
    let program = programs.get(&program.summary.id).await?;
    let lesson = program
        .modules
        .first()
        .and_then(|module| module.lessons.first())
        .map(|lesson| lesson.id.clone())
        .ok_or_else(|| AppError::InternalError("fixture has no lesson".into()))?;
    let jobs = LearningCurriculumRepository::new(db.clone());
    let job = jobs
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: program.summary.id.clone(),
            expected_revision: program.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: json!({ "lessonIds": [lesson] }).to_string(),
            progress_total: 1,
        })
        .await?;
    JobStore::new(db.clone()).claim(&job.id).await?;
    Ok((db.clone(), jobs, job.id, lesson))
}

#[tokio::test]
async fn a_draft_saved_in_other_whitespace_keeps_its_claim_inventory() -> Result<()> {
    let (database, jobs, job_id, lesson) = lesson_job().await?;
    let draft = r#"{"blocks":[{"body":"Unpublished lesson draft"}]}"#;
    let pretty = serde_json::to_string_pretty(&serde_json::from_str::<Value>(draft)?)?;
    run(&database, &jobs, &job_id, &lesson, async {
        resume("inputs".into()).await?;
        save(draft).await?;
        record_claim_inventory(draft, "audited-inventory".into()).await?;
        save(&pretty).await?;
        assert_eq!(
            claim_inventory(&pretty).await?.as_deref(),
            Some("audited-inventory")
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_saved_value_is_read_back_under_its_key_and_not_written_again() -> Result<()> {
    let (database, jobs, job_id, lesson) = lesson_job().await?;
    run(&database, &jobs, &job_id, &lesson, async {
        let written = staged("proving", async { Ok(vec![json!("written once")]) }).await?;
        let resumed = staged("proving", async {
            Err::<Vec<Value>, _>(AppError::InternalError(
                "a saved value was written again".into(),
            ))
        })
        .await?;
        assert_eq!(resumed, written);

        let kneading = staged("kneading", async { Ok(vec![json!("its own")]) }).await?;
        assert_eq!(kneading, [json!("its own")]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn outside_a_job_a_value_is_written_each_time_and_nothing_is_saved() {
    let ran = std::sync::atomic::AtomicUsize::new(0);
    let ran = &ran;
    for _ in 0..2 {
        let written = staged("proving", async move {
            ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(vec![json!("written")])
        })
        .await
        .unwrap();
        assert_eq!(written, [json!("written")]);
    }
    assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 2);
}
