//! Practical activities, runs, checks, and simulations importers.
use super::super::{
    entries::PracticalPackSnapshot,
    interview_privacy::is_private_snapshot_path,
    invalid, json_string, parse,
    remap::{remap, remap_json_field, remap_json_string_field, remap_refs},
    validate_uuid, value_i64, value_option_str, value_str,
};
use super::enum_label;
use lattice_core::shared::error::Result;
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::WriteTx;
use std::collections::{HashMap, HashSet};

pub(in super::super) async fn insert_practical_snapshot(
    tx: &mut WriteTx,
    program_id: &str,
    snapshot: &PracticalPackSnapshot,
) -> Result<()> {
    use crate::practical_dto::{LearningPracticalPublicFileRole, LearningPracticalRuntimeKind};
    let mut file_rows: Vec<(&str, i64, &str, String, String, String, i64)> = Vec::new();
    for activity in &snapshot.activities {
        validate_uuid(&activity.id, "practical activity")?;
        validate_uuid(&activity.lesson_id, "practical lesson")?;
        let profile_available = if let Some(profile) = activity.runtime_profile_id.as_deref() {
            sqlx::query_scalar::<_, i64>("SELECT 1 FROM learning_runtime_profiles WHERE id=?")
                .bind(profile)
                .fetch_optional(&mut **tx)
                .await?
                .is_some()
        } else {
            false
        };
        let runtime = if profile_available
            && activity.runtime_kind == LearningPracticalRuntimeKind::Container
        {
            activity.runtime_kind
        } else {
            LearningPracticalRuntimeKind::None
        };
        let kind = enum_label(&activity.kind)?;
        let status = enum_label(&activity.status)?;
        let mode = enum_label(&activity.practice_mode)?;
        let runtime_name = enum_label(&runtime)?;
        let runtime_profile = if profile_available {
            activity.runtime_profile_id.as_deref()
        } else {
            None
        };
        let engine = if profile_available {
            activity
                .runtime_engine
                .as_ref()
                .map(enum_label)
                .transpose()?
        } else {
            None
        };
        let image = if profile_available {
            activity.runtime_image_id.as_deref()
        } else {
            None
        };
        let command = if profile_available {
            activity
                .runtime_command
                .as_ref()
                .map(json_string)
                .transpose()?
        } else {
            None
        };
        let limits = if profile_available {
            activity
                .runtime_limits
                .as_ref()
                .map(json_string)
                .transpose()?
        } else {
            None
        };
        sqlx::query("INSERT INTO learning_practical_activities(id,program_id,lesson_id,predecessor_id,kind,title,brief,status,practice_mode,allowed_aids_json,outcome_ids_json,source_version_ids_json,rubric_json,runtime_kind,runtime_profile_id,runtime_engine,runtime_image_id,runtime_command_json,runtime_limits_json,generator_model,revision,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&activity.id).bind(program_id).bind(&activity.lesson_id).bind(Option::<&str>::None).bind(kind).bind(&activity.title).bind(&activity.brief).bind(status).bind(mode).bind(json_string(&activity.allowed_aids)?).bind(json_string(&activity.outcome_ids)?).bind(json_string(&activity.source_version_ids)?).bind(json_string(&activity.rubric)?).bind(runtime_name).bind(runtime_profile).bind(engine).bind(image).bind(command).bind(limits).bind(&activity.generator_model).bind(activity.revision).bind(activity.created_at).bind(activity.updated_at).execute(&mut **tx).await?;
        for (ordinal, file) in activity.files.iter().enumerate() {
            if !matches!(
                file.role,
                LearningPracticalPublicFileRole::Starter
                    | LearningPracticalPublicFileRole::Reference
            ) || is_private_snapshot_path(&file.path)
            {
                return Err(invalid(
                    "A pack cannot import hidden practical evaluator files.",
                ));
            }
            if sha256_hex(&file.content) != file.content_sha256 {
                return Err(invalid("Practical activity file checksum does not match."));
            }
            let role = enum_label(&file.role)?;
            file_rows.push((
                &activity.id,
                ordinal as i64,
                &file.path,
                role,
                file.content.clone(),
                file.content_sha256.clone(),
                i64::from(file.editable),
            ));
        }
        if let Some(plan) = &activity.interview_plan {
            let content = json_string(plan)?;
            let checksum = sha256_hex(&content);
            file_rows.push((
                &activity.id,
                activity.files.len() as i64,
                crate::practice::practical_generation::INTERVIEW_PLAN_FILE_PATH,
                "reference".to_owned(),
                content,
                checksum,
                0,
            ));
        }
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_practical_files(activity_id,ordinal,path,role,content,content_sha256,editable) ",
        7,
        &file_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(&r.3)
                .push_bind(&r.4)
                .push_bind(&r.5)
                .push_bind(r.6);
        }
    );
    for activity in &snapshot.activities {
        if let Some(predecessor) = &activity.predecessor_id {
            sqlx::query("UPDATE learning_practical_activities SET predecessor_id=? WHERE program_id=? AND id=?")
                .bind(predecessor).bind(program_id).bind(&activity.id).execute(&mut **tx).await?;
        }
    }
    let activity_ids: HashSet<&str> = snapshot.activities.iter().map(|a| a.id.as_str()).collect();
    let run_snapshots_by_id: HashMap<&str, &serde_json::Value> = snapshot
        .run_snapshots
        .iter()
        .filter_map(|raw| {
            raw.get("runId")
                .and_then(serde_json::Value::as_str)
                .map(|id| (id, raw))
        })
        .collect();
    let mut check_rows = Vec::new();
    for run in &snapshot.runs {
        validate_uuid(&run.id, "practical run")?;
        if !activity_ids.contains(run.activity_id.as_str()) {
            return Err(invalid("Practical run references a missing activity."));
        }
        let status = enum_label(&run.status)?;
        let engine = run.engine.as_ref().map(enum_label).transpose()?;
        let checks = json_string(&run.checks)?;
        let raw_snapshot = run_snapshots_by_id
            .get(run.id.as_str())
            .copied()
            .ok_or_else(|| invalid("Pack omits a practical run's immutable activity snapshot."))?;
        let snapshot_json = value_str(raw_snapshot, "activitySnapshot")?.to_owned();
        let _: serde_json::Value = parse(snapshot_json.as_bytes())?;
        let files = json_string(&run.learner_files)?;
        let operation_id = value_str(raw_snapshot, "operationId")?;
        let payload_hash = value_str(raw_snapshot, "payloadHash")?;
        let exercise_session_id = value_option_str(raw_snapshot, "exerciseSessionId")?;
        let scope = value_option_str(raw_snapshot, "scope")?;
        if let Some(value) = scope.as_deref() {
            if !matches!(value, "shown" | "all" | "input") {
                return Err(invalid("Pack practical run scope is invalid."));
            }
        }
        sqlx::query("INSERT INTO learning_practical_runs(id,program_id,activity_id,activity_revision,activity_snapshot_json,practice_session_id,exercise_session_id,scope,operation_id,payload_hash,engine,image_id,status,learner_files_json,stdout,stderr,output_truncated,exit_code,duration_ms,check_results_json,created_at,completed_at) VALUES(?,?,?,?,?,?,(SELECT id FROM learning_exercise_sessions WHERE id=?),?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&run.id).bind(program_id).bind(&run.activity_id).bind(run.activity_revision).bind(snapshot_json).bind(&run.practice_session_id).bind(&exercise_session_id).bind(&scope).bind(operation_id).bind(payload_hash).bind(engine).bind(&run.image_id).bind(status).bind(files).bind(&run.stdout).bind(&run.stderr).bind(run.output_truncated as i64).bind(run.exit_code).bind(run.duration_ms).bind(checks).bind(run.created_at).bind(run.completed_at).execute(&mut **tx).await?;
        for (ordinal, check) in run.checks.iter().enumerate() {
            let status = enum_label(&check.status)?;
            let detail_json = check
                .detail
                .as_ref()
                .map(|detail| json_string(&detail.clone().without_hidden_content()))
                .transpose()?;
            check_rows.push((
                &run.id,
                ordinal as i64,
                &check.name,
                status,
                &check.message,
                check.duration_ms,
                detail_json,
            ));
        }
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_practical_run_checks(run_id,ordinal,name,status,message,duration_ms,detail_json) ",
        7,
        &check_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(&r.3)
                .push_bind(r.4)
                .push_bind(r.5)
                .push_bind(&r.6);
        }
    );
    let mut sim_rows = Vec::with_capacity(snapshot.simulations.len());
    for session in &snapshot.simulations {
        let id = value_str(session, "id")?;
        let activity = value_str(session, "activityId")?;
        let revision = value_i64(session, "activityRevision")?;
        let snapshot_json = value_str(session, "activitySnapshot")?;
        let operation = value_str(session, "operationId")?;
        let payload = value_str(session, "payloadHash")?;
        let status = value_str(session, "status")?;
        if !matches!(status, "active" | "submitted" | "cancelled") {
            return Err(invalid("Pack simulation status is invalid."));
        }
        sim_rows.push((
            id,
            activity,
            revision,
            snapshot_json,
            session
                .get("practiceSessionId")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_str),
            operation,
            payload,
            value_str(session, "learnerRole")?,
            value_str(session, "counterpartRole")?,
            status,
            value_i64(session, "revision")?,
            value_i64(session, "createdAt")?,
            value_i64(session, "updatedAt")?,
            session
                .get("submittedAt")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_i64),
        ));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_simulation_sessions(id,program_id,activity_id,activity_revision,activity_snapshot_json,practice_session_id,operation_id,payload_hash,learner_role,counterpart_role,status,revision,created_at,updated_at,submitted_at) ",
        15,
        &sim_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(program_id)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(r.3)
                .push_bind(r.4)
                .push_bind(r.5)
                .push_bind(r.6)
                .push_bind(r.7)
                .push_bind(r.8)
                .push_bind(r.9)
                .push_bind(r.10)
                .push_bind(r.11)
                .push_bind(r.12)
                .push_bind(r.13);
        }
    );
    let mut turn_rows = Vec::with_capacity(snapshot.simulation_turns.len());
    for turn in &snapshot.simulation_turns {
        let speaker = value_str(turn, "speaker")?;
        if !matches!(speaker, "learner" | "counterpart" | "coach") {
            return Err(invalid("Pack simulation turn speaker is invalid."));
        }
        let citations = value_str(turn, "citations")?;
        let _: serde_json::Value = parse(citations.as_bytes())?;
        turn_rows.push((
            value_str(turn, "id")?,
            value_str(turn, "sessionId")?,
            value_str(turn, "operationId")?,
            value_str(turn, "payloadHash")?,
            value_i64(turn, "ordinal")?,
            speaker,
            value_str(turn, "content")?,
            citations,
            turn.get("modelName").and_then(serde_json::Value::as_str),
            value_i64(turn, "createdAt")?,
        ));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_simulation_turns(id,program_id,session_id,operation_id,payload_hash,ordinal,speaker,content,citations_json,model_name,created_at) ",
        11,
        &turn_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(program_id)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(r.3)
                .push_bind(r.4)
                .push_bind(r.5)
                .push_bind(r.6)
                .push_bind(r.7)
                .push_bind(r.8)
                .push_bind(r.9);
        }
    );
    Ok(())
}

/// Point a practical snapshot at the imported course. Without learner
/// evidence the practice sessions it cites are not imported, so the links go.
pub(in super::super) fn remap_practical(
    snapshot: &mut PracticalPackSnapshot,
    program_id: &str,
    map: &HashMap<String, String>,
    with_evidence: bool,
    remaps_ids: bool,
) -> Result<()> {
    for activity in &mut snapshot.activities {
        activity.id = remap(map, &activity.id);
        activity.program_id = program_id.to_owned();
        activity.lesson_id = remap(map, &activity.lesson_id);
        activity.predecessor_id = activity.predecessor_id.as_deref().map(|id| remap(map, id));
        remap_refs(map, &mut activity.outcome_ids);
        remap_refs(map, &mut activity.source_version_ids);
        if let Some(plan) = &mut activity.interview_plan {
            remap_refs(map, &mut plan.researched_source_version_ids);
        }
    }
    for run in &mut snapshot.runs {
        run.id = remap(map, &run.id);
        run.program_id = program_id.to_owned();
        run.activity_id = remap(map, &run.activity_id);
        run.practice_session_id = if with_evidence {
            run.practice_session_id.as_deref().map(|id| remap(map, id))
        } else {
            None
        };
    }
    for raw in &mut snapshot.run_snapshots {
        remap_json_field(raw, "runId", map)?;
        remap_json_field(raw, "operationId", map)?;
        remap_json_field(raw, "exerciseSessionId", map)?;
        if remaps_ids {
            remap_json_string_field(raw, "activitySnapshot", map)?;
        }
    }
    for session in &mut snapshot.simulations {
        remap_json_field(session, "id", map)?;
        remap_json_field(session, "activityId", map)?;
        remap_json_field(session, "practiceSessionId", map)?;
        remap_json_field(session, "operationId", map)?;
        if remaps_ids {
            remap_json_string_field(session, "activitySnapshot", map)?;
        }
        if !with_evidence {
            if let Some(obj) = session.as_object_mut() {
                obj.insert("practiceSessionId".to_owned(), serde_json::Value::Null);
            }
        }
    }
    for turn in &mut snapshot.simulation_turns {
        remap_json_field(turn, "id", map)?;
        remap_json_field(turn, "sessionId", map)?;
        remap_json_field(turn, "operationId", map)?;
        if remaps_ids {
            remap_json_string_field(turn, "citations", map)?;
        }
    }
    Ok(())
}
