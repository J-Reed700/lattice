//! The plan a client reads: the accepted revision as the learner has left it.
use super::*;
use crate::{
    dto::{AcceptLearningProgramRequestDto, LearningProgramDto},
    repository::LearningRepository,
    tests::{fixture, pool},
};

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

#[tokio::test]
async fn the_plan_serves_the_accepted_revision_with_the_progress_its_protected_lessons_come_from(
) -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = active_program(&database).await?;
    let repo = LearningCurriculumRepository::new(database);
    let snapshot = repo
        .plan(&program.summary.id)
        .await?
        .accepted_revision
        .expect("accepted snapshot");
    let completed = &snapshot.modules[1].lessons[0];
    let practised = &snapshot.modules[1].lessons[1];
    assert_ne!(completed.state, LearningCurriculumLessonState::Completed);
    assert!(!practised.assessment_started);

    sqlx::query("UPDATE learning_lessons SET completed=1 WHERE id=?")
        .bind(&completed.id)
        .execute(&pool)
        .await?;
    let started = now();
    sqlx::query("INSERT INTO learning_practice_sessions(id,program_id,lesson_id,lesson_title,lesson_objective,task_prompt,status,mode,source_version_ids_json,rubric_json,created_at,updated_at) VALUES(?,?,?,?,?,'Describe how a rested dough handles differently from a fresh one.','active','practice','[]','[]',?,?)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&program.summary.id)
        .bind(&practised.id)
        .bind(&practised.title)
        .bind(&practised.objective)
        .bind(started)
        .bind(started)
        .execute(&pool)
        .await?;

    let plan = repo.plan(&program.summary.id).await?;
    let served = plan.accepted_revision.expect("accepted revision");
    let served_lesson = |id: &str| {
        served
            .modules
            .iter()
            .flat_map(|module| &module.lessons)
            .find(|each| each.id == id)
            .expect("a lesson of the snapshot")
    };
    assert_eq!(
        served_lesson(&completed.id).state,
        LearningCurriculumLessonState::Completed,
        "the served revision says the lesson is completed"
    );
    assert!(
        served_lesson(&practised.id).assessment_started,
        "the served revision says the lesson's practice began"
    );
    assert_eq!(
        plan.protected_lesson_ids,
        [completed.id.clone(), practised.id.clone()]
    );
    assert_eq!(
        plan.protected_lesson_ids,
        curriculum::protected_lesson_ids(&served),
        "the protected lessons are the ones the served revision's lessons make protected"
    );
    Ok(())
}
