//! The rule for what counts as started work, and the program-wide read of it.
use super::*;
use crate::{
    persistence::now,
    repository::LearningRepository,
    tests::{fixture, pool},
};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;

fn work(practised: &[&str], lessons: &[&str], modules: &[&str]) -> StartedWork {
    let set = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
    StartedWork {
        practised_lessons: set(practised),
        assessed_lessons: set(lessons),
        assessed_modules: set(modules),
    }
}

/// An accepted form with one item assessing `outcome_id`.
async fn form_on(pool: &SqlitePool, program_id: &str, outcome_id: &str) -> Result<()> {
    let blueprint_id = uuid::Uuid::new_v4().to_string();
    let candidate_id = uuid::Uuid::new_v4().to_string();
    let form_id = uuid::Uuid::new_v4().to_string();
    let created_at = now();
    sqlx::query("INSERT INTO learning_assessment_blueprints(id,program_id,revision,predecessor_revision,purpose,title,instructions,expected_minutes,allowed_aids_json,passing_score,rubric_json,feedback_timing,source_version_ids_json,status,change_reason,created_at) VALUES(?,?,1,NULL,'practice','A neutral assessment','Respond to the prompts.',20,'[]',0.6,'[]','immediate','[]','accepted','Initial',?)")
        .bind(&blueprint_id).bind(program_id).bind(created_at).execute(pool).await?;
    sqlx::query("INSERT INTO learning_assessment_candidates(id,program_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,source_version_ids_json,authored_by,author_model,content_sha256,created_at) VALUES(?,?,?,'single_choice',1,'A neutral prompt','[\"A\",\"B\"]',NULL,'[]','[]','person',NULL,?,?)")
        .bind(&candidate_id).bind(program_id).bind(outcome_id).bind(uuid::Uuid::new_v4().to_string()).bind(created_at).execute(pool).await?;
    sqlx::query(
        "INSERT INTO learning_assessment_candidate_outcomes(candidate_id,outcome_id) VALUES(?,?)",
    )
    .bind(&candidate_id)
    .bind(outcome_id)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO learning_assessment_forms(id,program_id,blueprint_id,blueprint_revision,retake_of_form_id,status,revision,title,instructions,expected_minutes,allowed_aids_json,purpose,passing_score,rubric_json,feedback_timing,source_version_ids_json,model_name,created_at,updated_at,submitted_at) VALUES(?,?,?,1,NULL,'active',0,'A neutral form','Respond to the prompts.',20,'[]','practice',0.6,'[]','immediate','[]',NULL,?,?,NULL)")
        .bind(&form_id).bind(program_id).bind(&blueprint_id).bind(created_at).bind(created_at).execute(pool).await?;
    sqlx::query("INSERT INTO learning_assessment_form_items(form_id,ordinal,candidate_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,points,previously_exposed) VALUES(?,0,?,?,'single_choice',1,'A neutral prompt','[\"A\",\"B\"]',NULL,'[]',1,0)")
        .bind(&form_id).bind(&candidate_id).bind(outcome_id).execute(pool).await?;
    sqlx::query("INSERT INTO learning_assessment_form_item_outcomes(form_id,item_ordinal,outcome_id) VALUES(?,0,?)")
        .bind(&form_id).bind(outcome_id).execute(pool).await?;
    Ok(())
}

#[test]
fn work_in_a_lesson_has_begun_by_its_practice_its_own_form_or_its_modules_form() {
    let started = work(&["glazing"], &["firing"], &["ceramics"]);
    assert!(
        started.covers("weaving", "glazing"),
        "a practice session on the lesson starts it"
    );
    assert!(
        started.covers("weaving", "firing"),
        "a form on an outcome of the lesson starts it"
    );
    assert!(
        started.covers("ceramics", "wedging"),
        "a form on an outcome of the module itself starts each of its lessons"
    );
    assert!(
        !started.covers("weaving", "wedging"),
        "work on other lessons and other modules starts no other lesson"
    );
}

#[tokio::test]
async fn a_form_on_a_lessons_own_outcome_starts_that_lesson_and_no_other() -> Result<()> {
    let pool = pool().await?;
    let database = Database::new(pool.clone());
    let program = fixture();
    LearningRepository::new(database.clone())
        .create(&program)
        .await?;
    let module = &program.modules[0];
    let (assessed, sibling) = (&module.lessons[0].id, &module.lessons[1].id);
    let outcome_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO learning_outcome_definitions(id,program_id,module_id,lesson_id,title,description,ordinal,created_at) VALUES(?,?,NULL,?,'Describe the idea','Describe the idea',0,?)")
        .bind(&outcome_id)
        .bind(&program.summary.id)
        .bind(assessed)
        .bind(now())
        .execute(&pool)
        .await?;
    form_on(&pool, &program.summary.id, &outcome_id).await?;

    let mut read = database.begin_read().await?;
    let started = StartedWork::of(&mut read, &program.summary.id).await?;
    assert!(started.covers(&module.id, assessed));
    assert!(
        !started.covers(&module.id, sibling),
        "a form on one lesson's outcome leaves its sibling lessons unstarted"
    );
    assert!(!started.covers(&program.modules[1].id, &program.modules[1].lessons[0].id));
    Ok(())
}
