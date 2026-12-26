//! Reading the practical workspace, runtime profiles, runs and simulations back into DTOs.
use super::{
    decode, parse_check_status, parse_engine, parse_kind, parse_mode, parse_run_status,
    parse_speaker, simulation_status, uuid, LearningPracticalRepository,
    PracticalWorkspaceSnapshot,
};
use crate::embedded_runtime::LearningBuiltinRuntime;
use crate::practical_dto::*;
use lattice_core::shared::error::{AppError, Result};
use sqlx::Row;
use std::collections::HashMap;

impl LearningPracticalRepository {
    pub async fn workspace(&self, program_id: &str) -> Result<PracticalWorkspaceSnapshot> {
        uuid(program_id, "program")?;
        let mut tx = self.db.begin_read().await?;
        let workspace = Self::workspace_on(&mut tx, program_id).await?;
        tx.commit().await?;
        Ok(workspace)
    }

    pub(crate) async fn workspace_on(
        connection: &mut sqlx::SqliteConnection,
        program_id: &str,
    ) -> Result<PracticalWorkspaceSnapshot> {
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM learning_programs WHERE id=?")
            .bind(program_id)
            .fetch_optional(&mut *connection)
            .await?;
        if exists.is_none() {
            return Err(AppError::NotFound("Learning program not found".into()));
        }
        let profiles = Self::profiles_on(connection).await?;
        let activity_rows = sqlx::query(
            "SELECT * FROM learning_practical_activities WHERE program_id=? ORDER BY created_at DESC,id",
        )
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
        let mut files_by_activity: HashMap<String, Vec<sqlx::sqlite::SqliteRow>> = HashMap::new();
        if !activity_rows.is_empty() {
            let file_rows = sqlx::query(
                "SELECT f.* FROM learning_practical_files f JOIN learning_practical_activities a ON a.id=f.activity_id WHERE a.program_id=? AND f.role IN ('starter','reference') ORDER BY f.activity_id, f.ordinal",
            )
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?;
            for file in file_rows {
                let activity_id: String = file.get("activity_id");
                files_by_activity.entry(activity_id).or_default().push(file);
            }
        }
        let mut activities = Vec::with_capacity(activity_rows.len());
        let mut builtin_versions = HashMap::new();
        for row in activity_rows {
            let id: String = row.get("id");
            builtin_versions.insert(id.clone(), row.get("builtin_runtime_version"));
            let file_rows = files_by_activity.remove(&id).unwrap_or_default();
            activities.push(Self::parse_activity_rows(row, file_rows)?);
        }
        let run_rows = sqlx::query(
            "SELECT * FROM learning_practical_runs WHERE program_id=? ORDER BY created_at DESC,id",
        )
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
        let mut checks_by_run: HashMap<String, Vec<sqlx::sqlite::SqliteRow>> = HashMap::new();
        if !run_rows.is_empty() {
            let check_rows = sqlx::query(
                "SELECT c.* FROM learning_practical_run_checks c JOIN learning_practical_runs r ON r.id=c.run_id WHERE r.program_id=? ORDER BY c.run_id, c.ordinal",
            )
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?;
            for check in check_rows {
                let run_id: String = check.get("run_id");
                checks_by_run.entry(run_id).or_default().push(check);
            }
        }
        let mut runs = Vec::with_capacity(run_rows.len());
        for row in run_rows {
            let id: String = row.get("id");
            let check_rows = checks_by_run.remove(&id).unwrap_or_default();
            runs.push(Self::parse_run_rows(row, check_rows)?);
        }
        let simulation_rows = sqlx::query(
            "SELECT * FROM learning_simulation_sessions WHERE program_id=? ORDER BY created_at DESC,id",
        )
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
        let mut turns_by_session: HashMap<String, Vec<sqlx::sqlite::SqliteRow>> = HashMap::new();
        if !simulation_rows.is_empty() {
            let turn_rows = sqlx::query(
                "SELECT * FROM learning_simulation_turns WHERE program_id=? ORDER BY session_id, ordinal",
            )
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?;
            for turn in turn_rows {
                let session_id: String = turn.get("session_id");
                turns_by_session.entry(session_id).or_default().push(turn);
            }
        }
        // Load source full texts at most once per workspace (never once per simulation session).
        let version_texts = if turns_by_session.is_empty() {
            HashMap::new()
        } else {
            crate::references::source_library::version_texts_on(&mut *connection, program_id)
                .await?
        };
        let mut simulations = Vec::with_capacity(simulation_rows.len());
        for row in simulation_rows {
            let id: String = row.get("id");
            let turn_rows = turns_by_session.remove(&id).unwrap_or_default();
            simulations.push(Self::parse_simulation_rows(row, turn_rows, &version_texts)?);
        }
        Ok(PracticalWorkspaceSnapshot {
            workspace: LearningPracticalWorkspaceDto {
                program_id: program_id.into(),
                builtin_runtimes: Vec::new(),
                runtime_capabilities: Vec::new(),
                runtime_profiles: profiles,
                activities,
                runs,
                simulations,
            },
            builtin_versions,
        })
    }

    pub(crate) async fn profiles(&self) -> Result<Vec<LearningRuntimeProfileDto>> {
        let mut tx = self.db.begin_read().await?;
        let profiles = Self::profiles_on(&mut tx).await?;
        tx.commit().await?;
        Ok(profiles)
    }

    async fn profiles_on(
        connection: &mut sqlx::SqliteConnection,
    ) -> Result<Vec<LearningRuntimeProfileDto>> {
        let rows = sqlx::query("SELECT * FROM learning_runtime_profiles ORDER BY name,id")
            .fetch_all(&mut *connection)
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(LearningRuntimeProfileDto {
                    id: row.get("id"),
                    name: row.get("name"),
                    engine: parse_engine(row.get("engine"))?,
                    image_id: row.get("image_id"),
                    command: decode(row.get("command_json"))?,
                    limits: decode(row.get("limits_json"))?,
                    enabled: row.get::<i64, _>("enabled") != 0,
                    revision: row.get("revision"),
                    created_at: row.get("created_at"),
                    updated_at: row.get("updated_at"),
                })
            })
            .collect()
    }

    fn parse_activity_rows(
        row: sqlx::sqlite::SqliteRow,
        file_rows: Vec<sqlx::sqlite::SqliteRow>,
    ) -> Result<LearningPracticalActivityDto> {
        let id: String = row.get("id");
        let mut files = Vec::new();
        let mut interview_plan = None;
        for file in file_rows {
            let path: String = file.get("path");
            // A pack or older writer may mislabel reserved private paths.
            if path == crate::practice::interview_answers::INTERVIEW_ANSWERS_FILE_PATH
                || path == crate::practice::coding::problem::PROBLEM_FILE_PATH
            {
                continue;
            }
            let content: String = file.get("content");
            if path == crate::practice::practical_generation::INTERVIEW_PLAN_FILE_PATH {
                interview_plan = Some(
                    serde_json::from_str::<LearningInterviewPlanDto>(&content).map_err(
                        |error| {
                            AppError::Database(format!("Saved interview plan is invalid: {error}"))
                        },
                    )?,
                );
                continue;
            }
            files.push(LearningPracticalFileDto {
                path,
                role: match file.get::<String, _>("role").as_str() {
                    "starter" => LearningPracticalPublicFileRole::Starter,
                    "reference" => LearningPracticalPublicFileRole::Reference,
                    _ => {
                        return Err(AppError::Database(
                            "Hidden practical file leaked into public query".into(),
                        ))
                    }
                },
                content,
                content_sha256: file.get("content_sha256"),
                editable: file.get::<i64, _>("editable") != 0,
            });
        }
        let builtin_runtime = row
            .get::<Option<String>, _>("builtin_runtime")
            .as_deref()
            .map(LearningBuiltinRuntime::parse)
            .transpose()?;
        let runtime_kind = if builtin_runtime.is_some() {
            LearningPracticalRuntimeKind::Builtin
        } else if row.get::<String, _>("runtime_kind") == "container" {
            LearningPracticalRuntimeKind::Container
        } else {
            LearningPracticalRuntimeKind::None
        };
        let profile_id: Option<String> = row.get("runtime_profile_id");
        let frozen_engine = row
            .get::<Option<String>, _>("runtime_engine")
            .as_deref()
            .map(parse_engine)
            .transpose()?;
        Ok(LearningPracticalActivityDto {
            id,
            program_id: row.get("program_id"),
            lesson_id: row.get("lesson_id"),
            predecessor_id: row.get("predecessor_id"),
            kind: parse_kind(row.get("kind"))?,
            title: row.get("title"),
            brief: row.get("brief"),
            status: match row.get::<String, _>("status").as_str() {
                "draft" => LearningPracticalActivityStatus::Draft,
                "ready" => LearningPracticalActivityStatus::Ready,
                "retired" => LearningPracticalActivityStatus::Retired,
                _ => {
                    return Err(AppError::Database(
                        "Invalid practical activity status".into(),
                    ))
                }
            },
            practice_mode: parse_mode(row.get("practice_mode"))?,
            allowed_aids: decode(row.get("allowed_aids_json"))?,
            outcome_ids: decode(row.get("outcome_ids_json"))?,
            source_version_ids: decode(row.get("source_version_ids_json"))?,
            rubric: decode(row.get("rubric_json"))?,
            runtime_kind,
            builtin_runtime,
            runtime_profile_id: profile_id,
            runtime_engine: frozen_engine,
            runtime_image_id: row.get("runtime_image_id"),
            runtime_command: row
                .get::<Option<String>, _>("runtime_command_json")
                .as_deref()
                .map(decode)
                .transpose()?,
            runtime_limits: row
                .get::<Option<String>, _>("runtime_limits_json")
                .as_deref()
                .map(decode)
                .transpose()?,
            // The service fills these before the snapshot becomes a public DTO.
            runtime_available: false,
            runtime_unavailable_reason: None,
            generator_model: row.get("generator_model"),
            files,
            interview_plan,
            revision: row.get("revision"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    async fn parse_run(
        connection: &mut sqlx::SqliteConnection,
        row: sqlx::sqlite::SqliteRow,
    ) -> Result<LearningPracticalRunDto> {
        let id: String = row.get("id");
        let check_rows = sqlx::query(
            "SELECT * FROM learning_practical_run_checks WHERE run_id=? ORDER BY ordinal",
        )
        .bind(&id)
        .fetch_all(&mut *connection)
        .await?;
        Self::parse_run_rows(row, check_rows)
    }

    fn parse_run_rows(
        row: sqlx::sqlite::SqliteRow,
        check_rows: Vec<sqlx::sqlite::SqliteRow>,
    ) -> Result<LearningPracticalRunDto> {
        let id: String = row.get("id");
        let checks = check_rows
            .into_iter()
            .map(|check| {
                let detail_json: Option<String> = check.get("detail_json");
                let detail = match detail_json {
                    Some(text) if !text.trim().is_empty() => Some(
                        serde_json::from_str::<CaseCheckDetailDto>(&text)
                            .map_err(|error| {
                                AppError::Database(format!(
                                    "Saved case check detail is invalid: {error}"
                                ))
                            })?
                            .without_hidden_content(),
                    ),
                    _ => None,
                };
                Ok(LearningPracticalCheckResultDto {
                    name: check.get("name"),
                    status: parse_check_status(check.get("status"))?,
                    message: check.get("message"),
                    duration_ms: check.get("duration_ms"),
                    detail,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(LearningPracticalRunDto {
            id,
            program_id: row.get("program_id"),
            activity_id: row.get("activity_id"),
            activity_revision: row.get("activity_revision"),
            practice_session_id: row.get("practice_session_id"),
            status: parse_run_status(row.get("status"))?,
            builtin_runtime: row
                .get::<Option<String>, _>("builtin_runtime")
                .as_deref()
                .map(LearningBuiltinRuntime::parse)
                .transpose()?,
            engine: row
                .get::<Option<String>, _>("engine")
                .as_deref()
                .map(parse_engine)
                .transpose()?,
            image_id: row.get("image_id"),
            learner_files: decode(row.get("learner_files_json"))?,
            stdout: row.get("stdout"),
            stderr: row.get("stderr"),
            output_truncated: row.get::<i64, _>("output_truncated") != 0,
            exit_code: row
                .get::<Option<i64>, _>("exit_code")
                .map(|value| value as i32),
            duration_ms: row.get("duration_ms"),
            checks,
            created_at: row.get("created_at"),
            completed_at: row.get("completed_at"),
        })
    }

    pub(super) async fn simulation_turns_on(
        connection: &mut sqlx::SqliteConnection,
        program_id: &str,
        session_id: &str,
    ) -> Result<Vec<LearningSimulationTurnDto>> {
        let turn_rows = sqlx::query(
            "SELECT * FROM learning_simulation_turns WHERE session_id=? ORDER BY ordinal",
        )
        .bind(session_id)
        .fetch_all(&mut *connection)
        .await?;
        if turn_rows.is_empty() {
            return Ok(Vec::new());
        }
        let version_texts =
            crate::references::source_library::version_texts_on(&mut *connection, program_id)
                .await?;
        Self::parse_turn_rows(turn_rows, &version_texts)
    }

    fn parse_turn_rows(
        turn_rows: Vec<sqlx::sqlite::SqliteRow>,
        version_texts: &HashMap<String, String>,
    ) -> Result<Vec<LearningSimulationTurnDto>> {
        turn_rows
            .into_iter()
            .map(|turn| {
                let mut citations: Vec<crate::dto::LearningPracticeCitationDto> =
                    decode(turn.get("citations_json"))?;
                crate::dto::LearningPracticeCitationDto::hydrate_list(
                    &mut citations,
                    version_texts,
                );
                Ok(LearningSimulationTurnDto {
                    id: turn.get("id"),
                    ordinal: turn.get("ordinal"),
                    speaker: parse_speaker(turn.get("speaker"))?,
                    content: turn.get("content"),
                    citations,
                    model_name: turn.get("model_name"),
                    created_at: turn.get("created_at"),
                })
            })
            .collect()
    }

    fn parse_simulation_rows(
        row: sqlx::sqlite::SqliteRow,
        turn_rows: Vec<sqlx::sqlite::SqliteRow>,
        version_texts: &HashMap<String, String>,
    ) -> Result<LearningSimulationSessionDto> {
        let id: String = row.get("id");
        let program_id: String = row.get("program_id");
        let turns = Self::parse_turn_rows(turn_rows, version_texts)?;
        Ok(LearningSimulationSessionDto {
            id,
            program_id,
            activity_id: row.get("activity_id"),
            activity_revision: row.get("activity_revision"),
            practice_session_id: row.get("practice_session_id"),
            learner_role: row.get("learner_role"),
            counterpart_role: row.get("counterpart_role"),
            status: simulation_status(row.get("status"))?,
            revision: row.get("revision"),
            turns,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
            submitted_at: row.get("submitted_at"),
        })
    }

    async fn parse_simulation(
        connection: &mut sqlx::SqliteConnection,
        row: sqlx::sqlite::SqliteRow,
    ) -> Result<LearningSimulationSessionDto> {
        let id: String = row.get("id");
        let program_id: String = row.get("program_id");
        let turns = Self::simulation_turns_on(&mut *connection, &program_id, &id).await?;
        Ok(LearningSimulationSessionDto {
            id,
            program_id,
            activity_id: row.get("activity_id"),
            activity_revision: row.get("activity_revision"),
            practice_session_id: row.get("practice_session_id"),
            learner_role: row.get("learner_role"),
            counterpart_role: row.get("counterpart_role"),
            status: simulation_status(row.get("status"))?,
            revision: row.get("revision"),
            turns,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
            submitted_at: row.get("submitted_at"),
        })
    }

    pub async fn run(&self, run_id: &str) -> Result<LearningPracticalRunDto> {
        uuid(run_id, "run")?;
        let mut tx = self.db.begin_read().await?;
        let connection = &mut *tx;
        let row = sqlx::query("SELECT * FROM learning_practical_runs WHERE id=?")
            .bind(run_id)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| AppError::NotFound("Practical run not found".into()))?;
        let result = Self::parse_run(connection, row).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn simulation(&self, session_id: &str) -> Result<LearningSimulationSessionDto> {
        uuid(session_id, "simulation")?;
        let mut tx = self.db.begin_read().await?;
        let connection = &mut *tx;
        let row = sqlx::query("SELECT * FROM learning_simulation_sessions WHERE id=?")
            .bind(session_id)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| AppError::NotFound("Simulation not found".into()))?;
        let result = Self::parse_simulation(connection, row).await?;
        tx.commit().await?;
        Ok(result)
    }
}
