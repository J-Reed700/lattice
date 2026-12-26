use super::*;
use crate::{
    dto::LearningProgramDto,
    pack::decode_learning_pack,
    pack_repository::LearningPackRepository,
    portability_dto::{LearningPackConflictPolicy, PreviewLearningPackImportRequestDto},
    repository::LearningRepository,
    tests::fixture,
};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;
use std::time::Duration;

async fn setup() -> Result<(
    tempfile::TempDir,
    SqlitePool,
    Database,
    LearningProgramDto,
    String,
)> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("replacement.sqlite");
    lattice_core::shared::testing::sqlite::write_migrated(&path).await?;
    let options = crate::test_support::file_options(path);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let database = Database::new(pool.clone());
    let program = fixture();
    LearningRepository::new(database.clone())
        .create(&program)
        .await?;
    let packs = LearningPackRepository::new(
        database.clone(),
        directory.path().join("learning-packs"),
        directory.path().to_path_buf(),
    );
    let exported = packs
        .export(&ExportLearningPackRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: program.summary.id.clone(),
            options: LearningPackExportOptionsDto {
                include_evidence: true,
                include_practical_artifacts: true,
                include_source_bodies: true,
                source_body_redistribution_confirmed: true,
            },
        })
        .await?;
    let preview_id = uuid::Uuid::new_v4().to_string();
    let preview = packs
        .preview(&PreviewLearningPackImportRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            preview_id: preview_id.clone(),
            source_path: exported.exports[0].destination_path.clone(),
            conflict_policy: LearningPackConflictPolicy::ReplaceAfterBackup,
        })
        .await?;
    assert!(preview.import_previews[0].can_apply);
    Ok((directory, pool, database, program, preview_id))
}

async fn backup_program(backup: &BackupExportRecord) -> Result<LearningProgramDto> {
    let bytes = tokio::fs::read(&backup.destination_path).await?;
    let decoded = decode_learning_pack(&bytes)?;
    Ok(serde_json::from_slice(
        &decoded.entries[crate::pack::sections::PROGRAM_ENTRY],
    )?)
}

#[tokio::test]
async fn replacement_keeps_other_writers_out_until_after_delete_or_rollback() -> Result<()> {
    let (directory, pool, database, program, preview_id) = setup().await?;
    let (mut tx, backup) = prepare_apply(
        &database,
        directory.path(),
        &preview_id,
        &program.summary.id,
        true,
    )
    .await?;
    let saved = backup_program(&backup.expect("durable backup")).await?;
    assert_eq!(saved.summary.title, program.summary.title);

    let write = sqlx::query("UPDATE learning_programs SET title='Later save' WHERE id=?")
        .bind(&program.summary.id)
        .execute(&pool);
    tokio::pin!(write);
    tokio::select! {
        result = &mut write => panic!("A writer slipped between backup and replacement: {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
    }
    sqlx::query("DELETE FROM learning_programs WHERE id=?")
        .bind(&program.summary.id)
        .execute(&mut *tx)
        .await?;
    tokio::select! {
        result = &mut write => panic!("A writer escaped the replacement transaction: {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
    }
    // A failed restoration leaves the old program intact, then releases writers.
    tx.rollback().await?;
    assert_eq!(write.await?.rows_affected(), 1);
    assert_eq!(
        LearningRepository::new(database.clone())
            .get(&program.summary.id)
            .await?
            .summary
            .title,
        "Later save"
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn replacement_captures_prior_writer_even_without_a_program_revision_bump() -> Result<()> {
    let (directory, pool, database, program, preview_id) = setup().await?;
    let mut writer = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE learning_programs SET title='Saved while import was starting' WHERE id=?")
        .bind(&program.summary.id)
        .execute(&mut *writer)
        .await?;
    let begin = async {
        prepare_apply(
            &database,
            directory.path(),
            &preview_id,
            &program.summary.id,
            true,
        )
        .await
    };
    tokio::pin!(begin);
    tokio::select! {
        _ = &mut begin => panic!("Backup started before the prior writer committed"),
        _ = tokio::time::sleep(Duration::from_millis(100)) => {},
    }
    writer.commit().await?;
    let (tx, backup) = begin.await?;
    let saved = backup_program(&backup.expect("durable backup")).await?;
    assert_eq!(saved.summary.title, "Saved while import was starting");
    assert_eq!(saved.summary.revision, program.summary.revision);
    tx.rollback().await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn replacement_rechecks_unportable_state_after_preview() -> Result<()> {
    let (directory, pool, database, program, preview_id) = setup().await?;
    let activity_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO learning_practical_activities(id,program_id,lesson_id,kind,title,brief,status,practice_mode,allowed_aids_json,outcome_ids_json,source_version_ids_json,rubric_json,runtime_kind,generator_model,revision,created_at,updated_at) VALUES(?,?,?,'project','Protected project','A project with a private evaluator','ready','practice','[]','[]','[]','[]','none','test-model',0,1,1)")
        .bind(&activity_id).bind(&program.summary.id).bind(&program.modules[0].lessons[0].id)
        .execute(&pool).await?;
    sqlx::query("INSERT INTO learning_practical_files(activity_id,ordinal,path,role,content,content_sha256,editable) VALUES(?,0,'checks/test.sh','check','assertion','private-check-hash',0)")
        .bind(&activity_id).execute(&pool).await?;
    let error = match prepare_apply(
        &database,
        directory.path(),
        &preview_id,
        &program.summary.id,
        true,
    )
    .await
    {
        Ok(_) => panic!("Replacement must refuse newly added unportable data"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("hidden practical evaluators"));
    assert_eq!(
        LearningRepository::new(database.clone())
            .get(&program.summary.id)
            .await?
            .summary
            .title,
        program.summary.title
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn replacement_blocks_when_unexported_v2_tables_have_rows() -> Result<()> {
    let (directory, pool, database, program, preview_id) = setup().await?;
    let lesson_id = &program.modules[0].lessons[0].id;
    sqlx::query("INSERT INTO learning_practice_profiles(program_id,details,revision,updated_at) VALUES(?,'Rust interview',1,10)")
        .bind(&program.summary.id)
        .execute(&pool)
        .await?;
    let err = prepare_apply(
        &database,
        directory.path(),
        &preview_id,
        &program.summary.id,
        true,
    )
    .await
    .err()
    .expect("practice profile blocks replace");
    assert!(err.to_string().contains("practice profiles"), "{err}");

    sqlx::query("DELETE FROM learning_practice_profiles WHERE program_id=?")
        .bind(&program.summary.id)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO learning_course_plan_lessons(program_id,outline_revision,lesson_id,entry_json,entry_revision,created_at) VALUES(?,0,?,'{}',1,10)")
        .bind(&program.summary.id)
        .bind(lesson_id)
        .execute(&pool)
        .await?;
    let err = prepare_apply(
        &database,
        directory.path(),
        &preview_id,
        &program.summary.id,
        true,
    )
    .await
    .err()
    .expect("course plan blocks replace");
    assert!(err.to_string().contains("course plan entries"), "{err}");

    sqlx::query("DELETE FROM learning_course_plan_lessons WHERE program_id=?")
        .bind(&program.summary.id)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO learning_lesson_teaching_findings(lesson_id,finding_key,kind,site,unit_index,unit_title,unit_sha256,note,repairs,state,found_at) VALUES(?,'teaching:lesson','teaching','lesson',NULL,'Intro','sha','Clarify',0,'waiting',10)")
        .bind(lesson_id)
        .execute(&pool)
        .await?;
    let err = prepare_apply(
        &database,
        directory.path(),
        &preview_id,
        &program.summary.id,
        true,
    )
    .await
    .err()
    .expect("teaching findings block replace");
    assert!(
        err.to_string().contains("lesson teaching findings"),
        "{err}"
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn replacement_preserves_local_study_deck_target_date() -> Result<()> {
    let (directory, pool, database, program, _preview_id) = setup().await?;
    let deck_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO study_decks(id,title,focus,study_goal,model_name,created_at) VALUES(?,'Course Deck','','','test-model',1)",
    )
    .bind(&deck_id)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO learning_memory(program_id,journal_id,deck_id,created_at) VALUES(?,NULL,?,1)",
    )
    .bind(&program.summary.id)
    .bind(&deck_id)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO study_deck_targets(deck_id,target_at) VALUES(?,1900000000)")
        .bind(&deck_id)
        .execute(&pool)
        .await?;

    let packs = LearningPackRepository::new(
        database.clone(),
        directory.path().join("learning-packs"),
        directory.path().to_path_buf(),
    );
    let exported = packs
        .export(&ExportLearningPackRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: program.summary.id.clone(),
            options: LearningPackExportOptionsDto {
                include_evidence: true,
                include_practical_artifacts: false,
                include_source_bodies: false,
                source_body_redistribution_confirmed: false,
            },
        })
        .await?;
    let preview_id = uuid::Uuid::new_v4().to_string();
    let previewed = packs
        .preview(&PreviewLearningPackImportRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            preview_id: preview_id.clone(),
            source_path: exported.exports[0].destination_path.clone(),
            conflict_policy: LearningPackConflictPolicy::ReplaceAfterBackup,
        })
        .await?;
    let preview = previewed
        .import_previews
        .iter()
        .find(|p| p.id == preview_id)
        .expect("replace preview");
    assert!(preview.can_apply);
    packs
        .apply(&crate::portability_dto::ApplyLearningPackImportRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            preview_id,
            expected_root_sha256: preview.manifest.root_sha256.clone(),
        })
        .await?;

    let restored_target: Option<i64> =
        sqlx::query_scalar("SELECT target_at FROM study_deck_targets WHERE deck_id=?")
            .bind(&deck_id)
            .fetch_optional(&pool)
            .await?;
    assert_eq!(restored_target, Some(1900000000));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn practical_export_and_import_preserves_scope_detail_and_strips_hidden_snapshots(
) -> Result<()> {
    let (directory, pool, database, program, _preview_id) = setup().await?;
    let lesson_id = &program.modules[0].lessons[0].id;
    let activity_id = uuid::Uuid::new_v4().to_string();
    let run_id = uuid::Uuid::new_v4().to_string();
    let op_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO learning_practical_activities(id,program_id,lesson_id,kind,title,brief,status,practice_mode,allowed_aids_json,outcome_ids_json,source_version_ids_json,rubric_json,runtime_kind,generator_model,revision,created_at,updated_at) VALUES(?,?,?,'exercise','Two Sum','Solve two sum','ready','practice','[]','[]','[]','[]','none','test-model',1,1,1)")
        .bind(&activity_id)
        .bind(&program.summary.id)
        .bind(lesson_id)
        .execute(&pool)
        .await?;
    let private_snapshot = serde_json::json!({
        "title": "Two Sum",
        "workspaceOwnerToken": "secret-token",
        "files": [
            {"path": "solution.py", "role": "starter", "content": "def solve(): pass"},
            {"path": "checks.py", "role": "check", "content": "SECRET_CHECK"},
            {"path": "problem/problem.json", "role": "reference", "content": "SECRET_PROBLEM"}
        ]
    })
    .to_string();
    let detail_json = serde_json::json!({
        "caseId": "example-1",
        "category": "basic",
        "visibility": "example",
        "scale": false,
        "mine": false,
        "status": "passed",
        "args": ["[1,2]"],
        "expected": "3",
        "actual": "3",
        "printed": null,
        "error": null,
        "elapsedMs": 4
    })
    .to_string();
    sqlx::query("INSERT INTO learning_practical_runs(id,program_id,activity_id,activity_revision,activity_snapshot_json,practice_session_id,exercise_session_id,scope,operation_id,payload_hash,engine,image_id,status,learner_files_json,stdout,stderr,output_truncated,exit_code,duration_ms,check_results_json,created_at,completed_at) VALUES(?,?,?,?,?,NULL,NULL,'shown',?,'hash',NULL,NULL,'passed','[]','','',0,0,10,'[]',2,3)")
        .bind(&run_id)
        .bind(&program.summary.id)
        .bind(&activity_id)
        .bind(1_i64)
        .bind(&private_snapshot)
        .bind(&op_id)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO learning_practical_run_checks(run_id,ordinal,name,status,message,duration_ms,detail_json) VALUES(?,0,'example-1','passed','ok',4,?)")
        .bind(&run_id)
        .bind(&detail_json)
        .execute(&pool)
        .await?;

    let packs = LearningPackRepository::new(
        database.clone(),
        directory.path().join("learning-packs"),
        directory.path().to_path_buf(),
    );
    let exported = packs
        .export(&ExportLearningPackRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: program.summary.id.clone(),
            options: LearningPackExportOptionsDto {
                include_evidence: false,
                include_practical_artifacts: true,
                include_source_bodies: false,
                source_body_redistribution_confirmed: false,
            },
        })
        .await?;
    let pack_path = exported.exports[0].destination_path.clone();
    let decoded = decode_learning_pack(&tokio::fs::read(&pack_path).await?)?;
    let practical_raw = String::from_utf8(
        decoded
            .entries
            .get(crate::pack::sections::PRACTICAL_ENTRY)
            .expect("practical entry")
            .clone(),
    )
    .expect("utf-8 practical entry");
    assert!(!practical_raw.contains("SECRET_CHECK"));
    assert!(!practical_raw.contains("SECRET_PROBLEM"));
    assert!(!practical_raw.contains("secret-token"));
    assert!(!practical_raw.contains("workspaceOwnerToken"));

    let preview_id = uuid::Uuid::new_v4().to_string();
    let previewed = packs
        .preview(&PreviewLearningPackImportRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            preview_id: preview_id.clone(),
            source_path: pack_path,
            conflict_policy: LearningPackConflictPolicy::CreateCopy,
        })
        .await?;
    let preview = previewed
        .import_previews
        .iter()
        .find(|p| p.id == preview_id)
        .expect("copy preview");
    assert!(preview.can_apply);
    let applied = packs
        .apply(&crate::portability_dto::ApplyLearningPackImportRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            preview_id,
            expected_root_sha256: preview.manifest.root_sha256.clone(),
        })
        .await?;
    let copy_program_id = applied.program_id;
    let restored: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT r.scope, c.detail_json FROM learning_practical_runs r JOIN learning_practical_run_checks c ON c.run_id=r.id WHERE r.program_id=?",
    )
    .bind(&copy_program_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(restored.0.as_deref(), Some("shown"));
    assert!(restored
        .1
        .as_deref()
        .is_some_and(|json| json.contains("\"caseId\":\"example-1\"")));
    pool.close().await;
    Ok(())
}
