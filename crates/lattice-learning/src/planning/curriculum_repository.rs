//! Persistence for accepted plan snapshots, diagnostics, and Learning's view of
//! its lesson jobs. Job rows and their lifecycle belong to the job runtime; this
//! repository admits lesson jobs against the course and keeps Learning's
//! `learning_jobs` facts beside them.
use crate::{
    curriculum::{
        self, LearningCurriculumChange, LearningCurriculumLesson, LearningCurriculumLessonState,
        LearningCurriculumModule, LearningCurriculumRevision,
    },
    operations::Operation,
    persistence::{decode, encode, hash, now},
    plan_dto::*,
};
#[cfg(test)]
use crate::{
    curriculum::{LearningGenerationJob, LearningGenerationJobKind, LearningGenerationJobStatus},
    repository::LearningRepository,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::{Database, WriteTx};
#[cfg(test)]
use lattice_core::shared::runtime::jobs::JobStore;
use sqlx::Row;
use std::collections::HashMap;

#[path = "generation_recovery.rs"]
mod generation_recovery;
pub(crate) use generation_recovery::lesson_failure;
pub use generation_recovery::{lesson_job_config, LESSON_PREPARATION};

pub(crate) mod corrections;
mod diagnostics;
mod jobs;
mod preparation;
mod prioritize;
mod programs;
mod reset;
mod started_work;
pub use jobs::CancelPreflight;
pub(crate) use prioritize::lesson_rank_in;
pub use programs::ProgramVerifierAudit;

use diagnostics::decode_diagnostic_row;
use started_work::StartedWork;

#[cfg(test)]
#[path = "generation_context_tests.rs"]
mod generation_context_tests;

pub fn stable_job_operation_id(program_id: &str, lesson_id: &str, revision: i64) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(
        format!("learning-prepare:{program_id}:{lesson_id}:{revision}").as_bytes(),
    );
    let mut bytes = [0u8; 16];
    if let Some(prefix) = digest.get(..bytes.len()) {
        bytes.copy_from_slice(prefix);
    }
    if let Some(version_byte) = bytes.get_mut(6) {
        *version_byte = (*version_byte & 0x0f) | 0x50;
    }
    if let Some(variant_byte) = bytes.get_mut(8) {
        *variant_byte = (*variant_byte & 0x3f) | 0x80;
    }
    uuid::Uuid::from_bytes(bytes).to_string()
}

fn curriculum_operation<'a>(
    operation_id: &'a str,
    program_id: &'a str,
    kind: &'a str,
    payload_hash: &'a str,
    conflict: &'static str,
) -> Operation<'a> {
    Operation {
        id: operation_id,
        scope: "curriculum",
        kind,
        program_id: Some(program_id),
        subject_id: None,
        payload_hash,
        conflict,
    }
}
fn diagnostic_operation<'a>(
    operation_id: &'a str,
    program_id: &'a str,
    kind: &'a str,
    payload_hash: &'a str,
) -> Operation<'a> {
    Operation {
        id: operation_id,
        scope: "diagnostic",
        kind,
        program_id: Some(program_id),
        subject_id: None,
        payload_hash,
        conflict: if kind == "submit" {
            "Operation ID was reused with different diagnostic answers."
        } else {
            "Operation ID was reused with a different diagnostic request."
        },
    }
}
fn validate_operation_id(value: &str) -> Result<()> {
    uuid::Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AppError::InvalidInput("Operation ID must be a UUID.".into()))
}

#[derive(Clone)]
pub struct LearningCurriculumRepository {
    db: Database,
}

impl LearningCurriculumRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub(crate) async fn seed_accepted(&self, program_id: &str) -> Result<()> {
        let mut read = self.db.begin_read().await?;
        let seeded = Self::accepted_count(&mut read, program_id).await?;
        read.commit().await?;
        if seeded > 0 {
            return Ok(());
        }
        let mut tx = self.db.begin_write().await?;
        Self::seed_on(&mut tx, program_id).await?;
        tx.commit().await.map_err(AppError::from)
    }

    async fn accepted_count(conn: &mut sqlx::SqliteConnection, program_id: &str) -> Result<i64> {
        sqlx::query_scalar("SELECT count(*) FROM learning_curriculum_revisions WHERE program_id=? AND status='accepted'")
            .bind(program_id).fetch_one(conn).await.map_err(AppError::from)
    }

    async fn seed_on(conn: &mut WriteTx, program_id: &str) -> Result<()> {
        if Self::accepted_count(conn, program_id).await? > 0 {
            return Ok(());
        }
        let p = sqlx::query("SELECT id,current_lesson_id FROM learning_programs WHERE id=?")
            .bind(program_id)
            .fetch_optional(&mut **conn)
            .await?
            .ok_or_else(|| AppError::NotFound("Learning program not found".into()))?;
        let current: Option<String> = p.get("current_lesson_id");
        let started = StartedWork::of(conn, program_id).await?;
        let mut modules = Vec::new();
        let module_rows =
            sqlx::query("SELECT * FROM learning_modules WHERE program_id=? ORDER BY ordinal")
                .bind(program_id)
                .fetch_all(&mut **conn)
                .await?;
        for m in module_rows {
            let module_id: String = m.get("id");
            let outcome_labels: Vec<String> = decode(m.get("outcomes_json"))?;
            let mut outcome_ids = Vec::new();
            for (ordinal, label) in outcome_labels.iter().enumerate() {
                let existing:Option<String>=sqlx::query_scalar("SELECT id FROM learning_outcome_definitions WHERE program_id=? AND module_id=? AND title=? AND lesson_id IS NULL ORDER BY ordinal LIMIT 1")
                    .bind(program_id).bind(&module_id).bind(label).fetch_optional(&mut **conn).await?;
                let outcome_id = if let Some(id) = existing {
                    id
                } else {
                    let id = uuid::Uuid::new_v4().to_string();
                    sqlx::query("INSERT INTO learning_outcome_definitions(id,program_id,module_id,lesson_id,title,description,ordinal,created_at) VALUES(?,?,?,NULL,?,?,?,?)")
                        .bind(&id).bind(program_id).bind(&module_id).bind(label).bind(label).bind(ordinal as i64).bind(now()).execute(&mut **conn).await?;
                    id
                };
                outcome_ids.push(outcome_id);
            }
            let mut lessons = Vec::new();
            for l in sqlx::query("SELECT * FROM learning_lessons WHERE program_id=? AND module_id=? ORDER BY ordinal")
                .bind(program_id).bind(&module_id).fetch_all(&mut **conn).await? {
                let lesson_id: String = l.get("id");
                let assessment_started = started.covers(&module_id, &lesson_id);
                let completed = l.get::<i64, _>("completed") != 0;
                let preparation: String = l.get("preparation");
                lessons.push(LearningCurriculumLesson {
                    id: lesson_id,
                    title: l.get("title"),
                    objective: l.get("objective"),
                    estimated_minutes: l.get::<i64, _>("estimated_minutes").max(1) as u32,
                    state: if completed {
                        LearningCurriculumLessonState::Completed
                    } else if preparation == "ready" {
                        LearningCurriculumLessonState::Ready
                    } else {
                        LearningCurriculumLessonState::Outline
                    },
                    assessment_started,
                    replacement_lesson_id: None,
                });
            }
            modules.push(LearningCurriculumModule {
                id: module_id,
                title: m.get("title"),
                purpose: m.get("summary"),
                prerequisite_module_ids: decode(m.get("prerequisite_ids_json"))?,
                outcome_ids,
                lessons,
            });
        }
        if modules.is_empty() {
            return Err(AppError::InvalidState(
                "A program needs at least one module before its plan can be edited.".into(),
            ));
        }
        let mut revision = LearningCurriculumRevision {
            id: String::new(),
            program_id: program_id.into(),
            revision_number: 1,
            parent_revision_id: None,
            reason: String::new(),
            modules,
            created_at: 0,
        };
        Self::publish_accepted(
            conn,
            program_id,
            None,
            &mut revision,
            "Initial accepted curriculum snapshot",
            current.as_deref(),
            now(),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn next_curriculum_revision_number(
        conn: &mut sqlx::SqliteConnection,
        program_id: &str,
    ) -> Result<u32> {
        let max_revision: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(revision), 0) FROM learning_curriculum_revisions WHERE program_id=?",
        )
        .bind(program_id)
        .fetch_one(conn)
        .await?;
        u32::try_from(max_revision.saturating_add(1))
            .map_err(|_| AppError::InvalidState("Curriculum revision overflow.".into()))
    }

    /// Supersedes `predecessor_id` (if any), allocates `MAX(revision) + 1`,
    /// recomputes `required_lesson_count` from [`curriculum::required_count`],
    /// and inserts `snapshot` as the new `'accepted'` curriculum revision.
    pub(super) async fn publish_accepted(
        tx: &mut WriteTx,
        program_id: &str,
        predecessor_id: Option<&str>,
        snapshot: &mut LearningCurriculumRevision,
        reason: &str,
        resume_lesson_id: Option<&str>,
        at: i64,
    ) -> Result<()> {
        let next_revision = Self::next_curriculum_revision_number(tx, program_id).await?;
        snapshot.id = uuid::Uuid::new_v4().to_string();
        snapshot.revision_number = next_revision;
        snapshot.parent_revision_id = predecessor_id.map(str::to_owned);
        snapshot.reason = reason.to_owned();
        snapshot.created_at = at;
        curriculum::validate_curriculum(snapshot)?;
        let snapshot_json = encode(snapshot)?;
        let snapshot_hash = sha256_hex(&snapshot_json);
        let required = curriculum::required_count(&snapshot.modules) as i64;
        if let Some(predecessor) = predecessor_id {
            sqlx::query(
                "UPDATE learning_curriculum_revisions SET status='superseded' WHERE id=? AND status='accepted'",
            )
            .bind(predecessor)
            .execute(&mut **tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO learning_curriculum_revisions(\
             id,program_id,revision,predecessor_id,status,reason,snapshot_json,snapshot_sha256,\
             required_lesson_count,resume_lesson_id,created_at,accepted_at\
             ) VALUES(?,?,?,?,'accepted',?,?,?,?,?,?,?)",
        )
        .bind(&snapshot.id)
        .bind(program_id)
        .bind(i64::from(next_revision))
        .bind(predecessor_id)
        .bind(&snapshot.reason)
        .bind(snapshot_json)
        .bind(snapshot_hash)
        .bind(required)
        .bind(resume_lesson_id)
        .bind(at)
        .bind(at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// The program's accepted revision as it stands now: its stored snapshot
    /// brought up to the learner's progress, with what its row keeps beside it.
    async fn accepted_on(conn: &mut sqlx::SqliteConnection, program_id: &str) -> Result<Accepted> {
        let row = sqlx::query("SELECT id,snapshot_json,required_lesson_count,resume_lesson_id FROM learning_curriculum_revisions WHERE program_id=? AND status='accepted'")
            .bind(program_id).fetch_optional(&mut *conn).await?
            .ok_or_else(|| AppError::NotFound("Accepted curriculum not found".into()))?;
        let mut revision: LearningCurriculumRevision = decode(row.get("snapshot_json"))?;
        Self::bring_up_to_progress(conn, program_id, &mut revision).await?;
        Ok(Accepted {
            id: row.get("id"),
            revision,
            required_lesson_count: row.get::<i64, _>("required_lesson_count") as usize,
            resume_lesson_id: row.get("resume_lesson_id"),
        })
    }

    /// Brings an accepted snapshot's lessons up to what the learner has done
    /// since it was published: lessons completed, and lessons whose practice or
    /// assessment began. The program's lessons and started work are each read
    /// once, however many lessons the snapshot has.
    async fn bring_up_to_progress(
        conn: &mut sqlx::SqliteConnection,
        program_id: &str,
        snapshot: &mut LearningCurriculumRevision,
    ) -> Result<()> {
        let rows: HashMap<String, (bool, String)> = sqlx::query_as::<_, (String, i64, String)>(
            "SELECT id, completed, module_id FROM learning_lessons WHERE program_id=?",
        )
        .bind(program_id)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|(id, completed, module_id)| (id, (completed != 0, module_id)))
        .collect();
        let started = StartedWork::of(&mut *conn, program_id).await?;
        for lesson in snapshot
            .modules
            .iter_mut()
            .flat_map(|m| m.lessons.iter_mut())
        {
            let (completed, module_id) = rows.get(&lesson.id).ok_or_else(|| {
                AppError::Database(format!(
                    "Accepted curriculum lesson {} has no lesson row",
                    lesson.id
                ))
            })?;
            if *completed {
                lesson.state = LearningCurriculumLessonState::Completed;
            }
            lesson.assessment_started |= started.covers(module_id, &lesson.id);
        }
        Ok(())
    }

    pub async fn plan(&self, program_id: &str) -> Result<LearningPlanDto> {
        let mut read = self.db.begin_read().await?;
        if Self::accepted_count(&mut read, program_id).await? > 0 {
            let plan = Self::plan_on(&mut read, program_id).await?;
            read.commit().await?;
            return Ok(plan);
        }
        read.commit().await?;
        let mut tx = self.db.begin_write().await?;
        Self::seed_on(&mut tx, program_id).await?;
        let plan = Self::plan_on(&mut tx, program_id).await?;
        tx.commit().await?;
        Ok(plan)
    }

    async fn plan_on(
        conn: &mut sqlx::SqliteConnection,
        program_id: &str,
    ) -> Result<LearningPlanDto> {
        let program_revision =
            sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
                .bind(program_id)
                .fetch_one(&mut *conn)
                .await?;
        let accepted = Self::accepted_on(&mut *conn, program_id).await?;
        let protected_lesson_ids = curriculum::protected_lesson_ids(&accepted.revision);
        let draft_row = sqlx::query("SELECT snapshot_json,required_lesson_count,resume_lesson_id,id FROM learning_curriculum_revisions WHERE program_id=? AND status='draft' ORDER BY created_at DESC LIMIT 1")
            .bind(program_id).fetch_optional(&mut *conn).await?;
        let (draft, changes, after, resume) = if let Some(row) = draft_row {
            let revision: LearningCurriculumRevision = decode(row.get("snapshot_json"))?;
            let change_rows = sqlx::query("SELECT operation,lesson_id,before_json,after_json,explanation FROM learning_curriculum_changes WHERE revision_id=? ORDER BY ordinal")
                .bind(row.get::<String,_>("id")).fetch_all(&mut *conn).await?;
            let changes = change_rows
                .into_iter()
                .map(|r| {
                    let stored: Option<String> = r.get("after_json");
                    if let Some(value) = stored
                        .as_deref()
                        .and_then(|s| decode::<LearningCurriculumChange>(s).ok())
                    {
                        return Ok(value);
                    }
                    use crate::curriculum::LearningCurriculumChangeKind as K;
                    let op = r.get::<String, _>("operation");
                    let kind = match op.as_str() {
                        "add" => K::Added,
                        "move" => K::Moved,
                        "skip" => K::Skipped,
                        "replace" => K::Replaced,
                        "challenge" => K::Challenged,
                        other => {
                            return Err(AppError::Database(format!(
                                "Invalid stored curriculum change operation: {other}"
                            )));
                        }
                    };
                    let from_module_id: Option<String> = r.get("before_json");
                    let to_module_id: Option<String> = r.get("after_json");
                    Ok(LearningCurriculumChange {
                        kind,
                        lesson_id: r.get::<Option<String>, _>("lesson_id").unwrap_or_default(),
                        from_module_id,
                        to_module_id,
                        before: None,
                        after: None,
                        description: r.get("explanation"),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            (
                Some(revision),
                changes,
                row.get::<i64, _>("required_lesson_count") as usize,
                row.get("resume_lesson_id"),
            )
        } else {
            (
                None,
                vec![],
                accepted.required_lesson_count,
                accepted.resume_lesson_id,
            )
        };
        let jobs = Self::jobs_on(&mut *conn, program_id).await?;
        let diagnostic = sqlx::query("SELECT * FROM learning_diagnostic_attempts WHERE program_id=? ORDER BY created_at DESC,id DESC LIMIT 1")
            .bind(program_id).fetch_optional(&mut *conn).await?
            .map(|r| decode_diagnostic_row(&r)).transpose()?;
        Ok(LearningPlanDto {
            program_id: program_id.into(),
            program_revision,
            accepted_revision: Some(accepted.revision),
            draft_revision: draft,
            protected_lesson_ids,
            preview_changes: changes,
            required_lesson_count_before: accepted.required_lesson_count,
            required_lesson_count_after: after,
            resume_lesson_id: resume,
            jobs,
            latest_diagnostic: diagnostic,
        })
    }

    pub async fn preview(
        &self,
        request: &PreviewLearningCurriculumRevisionRequestDto,
    ) -> Result<LearningPlanDto> {
        validate_operation_id(&request.operation_id)?;
        let payload = hash(request)?;
        let mut tx = self.db.begin_write().await?;
        Self::seed_on(&mut tx, &request.program_id).await?;
        let operation = curriculum_operation(
            &request.operation_id,
            &request.program_id,
            "create_revision",
            &payload,
            "Operation ID was reused with a different curriculum request.",
        );
        if operation.seen(&mut tx).await? {
            let plan = Self::plan_on(&mut tx, &request.program_id).await?;
            tx.commit().await?;
            return Ok(plan);
        }
        let program_revision: i64 =
            sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
                .bind(&request.program_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Learning program not found".into()))?;
        if program_revision != request.expected_revision {
            return Err(AppError::Conflict(
                "Program changed; reload and retry.".into(),
            ));
        }
        let Accepted {
            id: accepted_id,
            revision: base,
            ..
        } = Self::accepted_on(&mut tx, &request.program_id).await?;
        let mut result = curriculum::apply_curriculum_revision(
            &base,
            None,
            crate::curriculum::LearningCurriculumRevisionRequest {
                revision_id: uuid::Uuid::new_v4().to_string(),
                expected_revision_number: base.revision_number,
                reason: request.reason.clone(),
                created_at: now(),
                operations: request.operations.clone(),
            },
        )?;
        let existing_draft: Option<String> = sqlx::query_scalar(
            "SELECT id FROM learning_curriculum_revisions WHERE program_id=? AND status='draft'",
        )
        .bind(&request.program_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = existing_draft {
            sqlx::query("DELETE FROM learning_curriculum_revisions WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        result.revision.revision_number =
            Self::next_curriculum_revision_number(&mut tx, &request.program_id).await?;
        curriculum::validate_curriculum(&result.revision)?;
        let json = encode(&result.revision)?;
        let digest = sha256_hex(&json);
        let required = result.required_lesson_count_after as i64;
        let cursor: Option<String> =
            sqlx::query_scalar("SELECT current_lesson_id FROM learning_programs WHERE id=?")
                .bind(&request.program_id)
                .fetch_one(&mut *tx)
                .await?;
        let resume = curriculum::apply_curriculum_revision(
            &base,
            cursor.as_deref(),
            crate::curriculum::LearningCurriculumRevisionRequest {
                revision_id: result.revision.id.clone(),
                expected_revision_number: base.revision_number,
                reason: request.reason.clone(),
                created_at: result.revision.created_at,
                operations: request.operations.clone(),
            },
        )?
        .resume_lesson_id;
        sqlx::query("INSERT INTO learning_curriculum_revisions(id,program_id,revision,predecessor_id,status,reason,snapshot_json,snapshot_sha256,required_lesson_count,resume_lesson_id,created_at,accepted_at) VALUES(?,?,?,?, 'draft',?,?,?,?,?,?,NULL)")
            .bind(&result.revision.id).bind(&request.program_id).bind(result.revision.revision_number as i64).bind(accepted_id).bind(&request.reason).bind(json).bind(digest).bind(required).bind(resume).bind(result.revision.created_at).execute(&mut *tx).await?;
        for (ordinal, change) in result.changes.iter().enumerate() {
            let op = match change.kind {
                crate::curriculum::LearningCurriculumChangeKind::Added => "add",
                crate::curriculum::LearningCurriculumChangeKind::Moved => "move",
                crate::curriculum::LearningCurriculumChangeKind::Skipped => "skip",
                crate::curriculum::LearningCurriculumChangeKind::Replaced => "replace",
                crate::curriculum::LearningCurriculumChangeKind::Challenged => "challenge",
            };
            sqlx::query("INSERT INTO learning_curriculum_changes(revision_id,ordinal,operation,lesson_id,before_json,after_json,explanation) VALUES(?,?,?,?,?,?,?)")
                .bind(&result.revision.id).bind(ordinal as i64).bind(op).bind(&change.lesson_id).bind(change.from_module_id.as_deref()).bind(encode(change)?).bind(&change.description).execute(&mut *tx).await?;
        }
        operation.record(&mut tx, &result.revision.id).await?;
        let plan = Self::plan_on(&mut tx, &request.program_id).await?;
        tx.commit().await?;
        Ok(plan)
    }

    pub async fn accept_revision(
        &self,
        request: &LearningCurriculumRevisionActionRequestDto,
    ) -> Result<LearningPlanDto> {
        validate_operation_id(&request.operation_id)?;
        let payload = hash(request)?;
        let mut tx = self.db.begin_write().await?;
        Self::seed_on(&mut tx, &request.program_id).await?;
        let operation = curriculum_operation(
            &request.operation_id,
            &request.program_id,
            "accept_revision",
            &payload,
            "Operation ID was reused with different curriculum data.",
        );
        if operation.seen(&mut tx).await? {
            let plan = Self::plan_on(&mut tx, &request.program_id).await?;
            tx.commit().await?;
            return Ok(plan);
        }
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&request.program_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("Learning program not found".into()))?;
        if revision != request.expected_revision {
            return Err(AppError::Conflict(
                "Program changed; reload and retry.".into(),
            ));
        }
        let draft=sqlx::query("SELECT snapshot_json,status FROM learning_curriculum_revisions WHERE id=? AND program_id=?").bind(&request.revision_id).bind(&request.program_id).fetch_optional(&mut *tx).await?.ok_or_else(||AppError::NotFound("Draft curriculum revision not found".into()))?;
        if draft.get::<String, _>("status") != "draft" {
            return Err(AppError::InvalidState(
                "Only a draft curriculum can be accepted.".into(),
            ));
        }
        let accepted: LearningCurriculumRevision = decode(draft.get("snapshot_json"))?;
        curriculum::validate_curriculum(&accepted)?;
        sqlx::query("UPDATE learning_curriculum_revisions SET status='superseded' WHERE program_id=? AND status='accepted'").bind(&request.program_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE learning_curriculum_revisions SET status='accepted',accepted_at=? WHERE id=? AND status='draft'").bind(now()).bind(&request.revision_id).execute(&mut *tx).await?;
        materialize(&mut tx, &accepted).await?;
        sqlx::query("UPDATE learning_programs SET revision=revision+1,current_lesson_id=? WHERE id=? AND revision=?").bind(sqlx::query_scalar::<_,Option<String>>("SELECT resume_lesson_id FROM learning_curriculum_revisions WHERE id=?").bind(&request.revision_id).fetch_one(&mut *tx).await?).bind(&request.program_id).bind(request.expected_revision).execute(&mut *tx).await?;
        operation.record(&mut tx, &request.revision_id).await?;
        let plan = Self::plan_on(&mut tx, &request.program_id).await?;
        tx.commit().await?;
        Ok(plan)
    }

    pub async fn discard_revision(
        &self,
        request: &DiscardLearningCurriculumRevisionRequestDto,
    ) -> Result<LearningPlanDto> {
        validate_operation_id(&request.operation_id)?;
        let payload = hash(request)?;
        let mut tx = self.db.begin_write().await?;
        let operation = curriculum_operation(
            &request.operation_id,
            &request.program_id,
            "discard_revision",
            &payload,
            "Operation ID was reused with different discard data.",
        );
        if operation.seen(&mut tx).await? {
            Self::seed_on(&mut tx, &request.program_id).await?;
            let plan = Self::plan_on(&mut tx, &request.program_id).await?;
            tx.commit().await?;
            return Ok(plan);
        }
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM learning_programs WHERE id=?")
            .bind(&request.program_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("Learning program not found".into()))?;
        if revision != request.expected_revision {
            return Err(AppError::Conflict(
                "Program changed; reload and retry.".into(),
            ));
        }
        let changed=sqlx::query("DELETE FROM learning_curriculum_revisions WHERE id=? AND program_id=? AND status='draft'").bind(&request.revision_id).bind(&request.program_id).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(AppError::NotFound(
                "Draft curriculum revision not found".into(),
            ));
        }
        operation.record(&mut tx, &request.revision_id).await?;
        Self::seed_on(&mut tx, &request.program_id).await?;
        let plan = Self::plan_on(&mut tx, &request.program_id).await?;
        tx.commit().await?;
        Ok(plan)
    }
}

async fn materialize(tx: &mut WriteTx, revision: &LearningCurriculumRevision) -> Result<()> {
    // Stage ordinals out of the target range before applying the reordered
    // snapshot; SQLite checks both unique keys per row, not at commit time.
    sqlx::query("UPDATE learning_modules SET ordinal=ordinal+1000000 WHERE program_id=?")
        .bind(&revision.program_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE learning_lessons SET ordinal=ordinal+1000000 WHERE program_id=?")
        .bind(&revision.program_id)
        .execute(&mut **tx)
        .await?;
    for (mi, module) in revision.modules.iter().enumerate() {
        let mut outcome_labels = Vec::new();
        for outcome_id in &module.outcome_ids {
            let title:Option<String>=sqlx::query_scalar("SELECT title FROM learning_outcome_definitions WHERE program_id=? AND module_id=? AND id=?").bind(&revision.program_id).bind(&module.id).bind(outcome_id).fetch_optional(&mut **tx).await?;
            let title = title.ok_or_else(|| {
                AppError::InvalidInput("Curriculum outcome must be a saved program outcome.".into())
            })?;
            outcome_labels.push(title);
        }
        sqlx::query("UPDATE learning_modules SET ordinal=?,title=?,summary=?,outcomes_json=? WHERE id=? AND program_id=?")
            .bind(mi as i64).bind(&module.title).bind(&module.purpose).bind(encode(&outcome_labels)?).bind(&module.id).bind(&revision.program_id).execute(&mut **tx).await?;
        for (li, lesson) in module.lessons.iter().enumerate() {
            let old = sqlx::query("SELECT id FROM learning_lessons WHERE id=? AND program_id=?")
                .bind(&lesson.id)
                .bind(&revision.program_id)
                .fetch_optional(&mut **tx)
                .await?;
            if old.is_none() {
                sqlx::query("INSERT INTO learning_lessons(id,program_id,module_id,ordinal,title,objective,estimated_minutes,preparation,completed,curriculum_state,replacement_lesson_id) VALUES(?,?,?,?,?,?,?,'outline',0,?,?)")
                    .bind(&lesson.id).bind(&revision.program_id).bind(&module.id).bind(li as i64).bind(&lesson.title).bind(&lesson.objective).bind(lesson.estimated_minutes as i64).bind(state_name(lesson.state)).bind(&lesson.replacement_lesson_id).execute(&mut **tx).await?;
            } else {
                let protected: i64 =
                    sqlx::query_scalar("SELECT completed FROM learning_lessons WHERE id=?")
                        .bind(&lesson.id)
                        .fetch_one(&mut **tx)
                        .await?;
                if protected == 0 && !lesson.assessment_started {
                    sqlx::query("UPDATE learning_lessons SET module_id=?,ordinal=?,title=?,objective=?,estimated_minutes=?,curriculum_state=?,replacement_lesson_id=? WHERE id=? AND program_id=?")
                    .bind(&module.id).bind(li as i64).bind(&lesson.title).bind(&lesson.objective).bind(lesson.estimated_minutes as i64).bind(state_name(lesson.state)).bind(&lesson.replacement_lesson_id).bind(&lesson.id).bind(&revision.program_id).execute(&mut **tx).await?;
                } else {
                    sqlx::query(
                        "UPDATE learning_lessons SET ordinal=? WHERE id=? AND program_id=?",
                    )
                    .bind(li as i64)
                    .bind(&lesson.id)
                    .bind(&revision.program_id)
                    .execute(&mut **tx)
                    .await?;
                }
            }
        }
    }
    Ok(())
}

fn state_name(state: LearningCurriculumLessonState) -> &'static str {
    match state {
        LearningCurriculumLessonState::Outline => "outline",
        LearningCurriculumLessonState::Ready => "ready",
        LearningCurriculumLessonState::Completed => "completed",
        LearningCurriculumLessonState::Skipped => "skipped",
        LearningCurriculumLessonState::Replaced => "replaced",
        LearningCurriculumLessonState::Challenged => "challenged",
    }
}

/// A program's accepted revision as it stands now, and what its row keeps
/// beside it.
struct Accepted {
    /// The id of the row the revision is stored in.
    id: String,
    /// The stored snapshot brought up to the learner's progress since it was
    /// published, so its lessons say what the protection rule reads.
    revision: LearningCurriculumRevision,
    required_lesson_count: usize,
    resume_lesson_id: Option<String>,
}

/// Learning's facts about a lesson job, kept beside the runtime's row.
#[derive(Clone)]
struct JobScope {
    program_id: String,
    base_revision_number: i64,
    content_revision: Option<i64>,
}

#[cfg(test)]
mod corrections_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod tests;
