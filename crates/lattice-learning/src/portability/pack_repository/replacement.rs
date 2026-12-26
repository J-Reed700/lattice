//! Replacement backups must describe exactly the database state being removed.
use super::{
    bank_entries::BANK_TABLES,
    evidence_tables::EVIDENCE_TABLES,
    export,
    files::{atomic_write, managed_path},
    guards, hash, invalid, json_string, now,
    records::BackupExportRecord,
    review_entries::REVIEW_TABLES,
};
use crate::{
    pack::encode_learning_pack_with_manifest,
    portability_dto::{ExportLearningPackRequestDto, LearningPackExportOptionsDto},
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::{Database, WriteTx};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::path::Path;

#[cfg(test)]
#[path = "replacement_tests.rs"]
mod tests;

/// Maximum optimistic-concurrency retries when another writer modifies the
/// replaced course during off-lock backup compression. This bounds retry loops
/// under sustained contention, not user data.
const MAX_BACKUP_OCC_ATTEMPTS: usize = 3;

async fn require_pending_preview(
    connection: &mut SqliteConnection,
    preview_id: &str,
) -> Result<()> {
    let pending = sqlx::query_scalar::<_, String>(
        "SELECT status FROM learning_pack_import_previews WHERE id=? AND status='pending'",
    )
    .bind(preview_id)
    .fetch_optional(&mut *connection)
    .await?;
    if pending.is_none() {
        return Err(invalid("Pack preview changed while it was being applied."));
    }
    Ok(())
}

/// Readies a `WriteTx` to apply the preview: the preview is still pending, no
/// job is preparing the course it replaces, and any replacement backup has been
/// snapshotted, compressed, and written to disk outside the global `WriteTx`
/// and then verified against the live state under `WriteTx`.
pub(super) async fn prepare_apply(
    database: &Database,
    managed_dir: &Path,
    preview_id: &str,
    program_id: &str,
    replaces_program: bool,
) -> Result<(WriteTx, Option<BackupExportRecord>)> {
    for _attempt in 0..MAX_BACKUP_OCC_ATTEMPTS {
        let (state_before, backup) = if replaces_program {
            capture_backup_outside_write_tx(database, managed_dir, preview_id, program_id).await?
        } else {
            (None, None)
        };

        let mut tx = database.begin_write().await?;
        sqlx::query("PRAGMA defer_foreign_keys=ON")
            .execute(&mut *tx)
            .await?;
        if let Err(err) = require_pending_preview(&mut tx, preview_id).await {
            let _ = tx.rollback().await;
            cleanup_stale_backup(backup.as_ref()).await;
            return Err(err);
        }
        if !replaces_program {
            return Ok((tx, None));
        }
        // A job may have started after the preview; deleting the course now would
        // remove its rows from under the worker.
        if guards::active_job_exists(&mut tx, program_id).await? {
            let _ = tx.rollback().await;
            cleanup_stale_backup(backup.as_ref()).await;
            return Err(invalid(guards::PREPARING));
        }
        let exists_now = sqlx::query_scalar::<_, i64>("SELECT 1 FROM learning_programs WHERE id=?")
            .bind(program_id)
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
        if exists_now {
            if let Err(err) = require_recoverable_on(&mut tx, program_id).await {
                let _ = tx.rollback().await;
                cleanup_stale_backup(backup.as_ref()).await;
                return Err(err);
            }
        }
        let state_after = if exists_now {
            Some(program_state_stamp(&mut tx, program_id).await?)
        } else {
            None
        };
        if state_after == state_before {
            return Ok((tx, backup));
        }
        // A concurrent writer modified the course while we compressed/wrote
        // the backup outside WriteTx; release WriteTx, discard the stale file,
        // and re-snapshot the newer committed state.
        tx.rollback().await?;
        cleanup_stale_backup(backup.as_ref()).await;
    }

    Err(invalid(
        "The course changed while preparing its replacement backup. Try applying the import again.",
    ))
}

/// Deletes the replaced program and its associated study deck inside the
/// replacing write transaction.
pub(super) async fn delete_replaced_program(tx: &mut WriteTx, program_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM study_decks WHERE id=(SELECT deck_id FROM learning_memory WHERE program_id=? AND deck_id IS NOT NULL)")
        .bind(program_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM learning_programs WHERE id=?")
        .bind(program_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn cleanup_stale_backup(backup: Option<&BackupExportRecord>) {
    if let Some(record) = backup {
        if let Err(error) = tokio::fs::remove_file(&record.destination_path).await {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    %error,
                    path = %record.destination_path,
                    "could not remove stale replacement backup after concurrent course update"
                );
            }
        }
    }
}

pub(super) async fn require_recoverable_on(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<()> {
    match unrecoverable_reason(connection, program_id).await? {
        Some(reason) => Err(invalid(reason)),
        None => Ok(()),
    }
}

/// Why replacing this course would lose data no pack can restore, in words
/// the preview shows as they are.
pub(super) async fn unrecoverable_reason(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<Option<String>> {
    // Derived retrieval chunks are rebuildable; hidden evaluator files and V2
    // course records omitted from this pack format are not. Local links
    // (lesson notes, deck targets, tangents, tutor chats, verifier consent)
    // are re-attached in the replacing transaction, and runtime profile
    // references survive whenever the profile exists on this computer. Check
    // under the replacement lock as well as during preview.
    const OMITTED: &[(&str, &str)] = &[
        ("hidden practical evaluators", "SELECT COUNT(*) FROM learning_practical_files f JOIN learning_practical_activities a ON a.id=f.activity_id WHERE a.program_id=? AND f.role IN ('check','solution')"),
        ("exercise sessions", "SELECT COUNT(*) FROM learning_exercise_sessions WHERE program_id=?"),
        ("exercise session events", "SELECT COUNT(*) FROM learning_exercise_session_events e JOIN learning_exercise_sessions s ON s.id=e.session_id WHERE s.program_id=?"),
        ("coding examples", "SELECT COUNT(*) FROM learning_coding_examples e JOIN learning_exercise_sessions s ON s.id=e.session_id WHERE s.program_id=?"),
        ("exercise scorecards", "SELECT COUNT(*) FROM learning_scorecards c JOIN learning_simulation_sessions s ON s.id=c.session_id WHERE s.program_id=?"),
        ("exercise debriefs", "SELECT COUNT(*) FROM learning_exercise_debriefs d JOIN learning_exercise_sessions s ON s.id=d.session_id WHERE s.program_id=?"),
        ("practice profiles", "SELECT COUNT(*) FROM learning_practice_profiles WHERE program_id=?"),
        ("practice fit decisions", "SELECT COUNT(*) FROM learning_practice_fits WHERE program_id=?"),
        ("course plan entries", "SELECT COUNT(*) FROM learning_course_plan_lessons WHERE program_id=?"),
        ("course plan history", "SELECT COUNT(*) FROM learning_course_plan_entry_history WHERE program_id=?"),
        ("drill lesson schedules", "SELECT COUNT(*) FROM learning_drill_lesson_schedules WHERE program_id=?"),
        ("drill lesson fit decisions", "SELECT COUNT(*) FROM learning_drill_lesson_fits WHERE program_id=?"),
        ("drill passage checks", "SELECT COUNT(*) FROM learning_drill_passage_checks WHERE program_id=?"),
        ("drill code checks", "SELECT COUNT(*) FROM learning_drill_code_checks WHERE program_id=?"),
        ("lesson teaching findings", "SELECT COUNT(*) FROM learning_lesson_teaching_findings f JOIN learning_lessons l ON l.id=f.lesson_id WHERE l.program_id=?"),
    ];
    for &(label, sql) in OMITTED {
        if sqlx::query_scalar::<_, i64>(sql)
            .bind(program_id)
            .fetch_one(&mut *connection)
            .await?
            > 0
        {
            return Ok(Some(format!("Replace was blocked because the target has {label} that this pack version cannot restore. The existing program was left unchanged.")));
        }
    }
    Ok(None)
}

/// Unfinished lesson reviews on this computer, which a replace discards: a
/// review that is not finished keeps its draft in its job's checkpoints, and
/// neither the pack nor the backup carries those. Said, not refused, so a
/// course with a failed lesson can still come back.
pub(super) async fn replace_warnings(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<Vec<String>> {
    let unfinished: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM learning_lesson_reviews WHERE program_id=? AND state<>'ready'",
    )
    .bind(program_id)
    .fetch_one(&mut *connection)
    .await?;
    Ok(match unfinished {
        0 => Vec::new(),
        1 => vec!["Replacing discards 1 unfinished lesson review on this computer; that lesson will need preparing again.".into()],
        count => vec![format!("Replacing discards {count} unfinished lesson reviews on this computer; those lessons will need preparing again.")],
    })
}

/// A tangent chat's place in a lesson: conversation, lesson, section index
/// and title, the selected passage, its context size and when it began.
type TangentLink = (
    String,
    String,
    Option<i64>,
    Option<String>,
    String,
    i64,
    i64,
);

/// The course's Verifier audit switch, web search and the consent given on
/// this computer, with its provider.
type VerifierConsent = (String, i64, Option<i64>, Option<String>);

/// What lives on this computer outside any pack: lesson notes in the
/// notebook, deck target dates, tangent chats, tutor chats, and the Verifier
/// audit consent given here.
/// Taken before the replaced course is deleted, which cascades it away.
pub(super) struct LocalLinks {
    journal_id: Option<String>,
    deck_target: Option<i64>,
    notes: Vec<(String, String, i64)>,
    tangents: Vec<TangentLink>,
    /// Each tutor chat's id and the lesson it was opened from.
    tutor_chats: Vec<(String, Option<String>)>,
    verifier: Option<VerifierConsent>,
}

pub(super) async fn snapshot_local_links(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<LocalLinks> {
    let journal_id = sqlx::query_scalar::<_, Option<String>>(
        "SELECT journal_id FROM learning_memory WHERE program_id=?",
    )
    .bind(program_id)
    .fetch_optional(&mut *connection)
    .await?
    .flatten();
    let deck_target = sqlx::query_scalar::<_, i64>(
        "SELECT t.target_at FROM study_deck_targets t JOIN learning_memory m ON m.deck_id=t.deck_id WHERE m.program_id=?",
    )
    .bind(program_id)
    .fetch_optional(&mut *connection)
    .await?;
    let notes = sqlx::query(
        "SELECT lesson_id,note_id,created_at FROM learning_lesson_note_links WHERE program_id=? ORDER BY rowid",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|row| (row.get("lesson_id"), row.get("note_id"), row.get("created_at")))
    .collect();
    let tangents = sqlx::query_as(
        "SELECT conversation_id,lesson_id,section_index,section_title,selected_text,context_message_count,created_at FROM learning_tangents WHERE program_id=? ORDER BY created_at,conversation_id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?;
    let tutor_chats = sqlx::query_as("SELECT id,lesson_id FROM conversations WHERE program_id=?")
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
    let verifier = sqlx::query_as(
        "SELECT verifier_audit,verifier_web_search,verifier_consent_at,verifier_consent_provider FROM learning_programs WHERE id=?",
    )
    .bind(program_id)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(LocalLinks {
        journal_id,
        deck_target,
        notes,
        tangents,
        tutor_chats,
        verifier,
    })
}

/// Put back onto the imported course what this computer held for the one it
/// replaced: notes, deck target date, and tangent chats on every lesson it
/// still has, its notebook when the pack's memory record has none, and the
/// Verifier consent.
pub(super) async fn restore_local_links(
    tx: &mut WriteTx,
    program_id: &str,
    saved: LocalLinks,
) -> Result<()> {
    if saved.journal_id.is_some() || !saved.notes.is_empty() {
        sqlx::query("INSERT OR IGNORE INTO learning_memory(program_id,journal_id,deck_id,created_at) VALUES(?,NULL,NULL,?)")
            .bind(program_id)
            .bind(now())
            .execute(&mut **tx)
            .await?;
    }
    if let Some(journal_id) = &saved.journal_id {
        sqlx::query("UPDATE learning_memory SET journal_id=? WHERE program_id=? AND journal_id IS NULL AND EXISTS(SELECT 1 FROM journals WHERE id=?)")
            .bind(journal_id)
            .bind(program_id)
            .bind(journal_id)
            .execute(&mut **tx)
            .await?;
    }
    if let Some(target_at) = saved.deck_target {
        sqlx::query(
            "INSERT OR REPLACE INTO study_deck_targets(deck_id,target_at) SELECT m.deck_id,? FROM learning_memory m WHERE m.program_id=? AND m.deck_id IS NOT NULL AND EXISTS(SELECT 1 FROM study_decks d WHERE d.id=m.deck_id)",
        )
        .bind(target_at)
        .bind(program_id)
        .execute(&mut **tx)
        .await?;
    }
    for (lesson_id, note_id, created_at) in saved.notes {
        sqlx::query("INSERT OR IGNORE INTO learning_lesson_note_links(program_id,lesson_id,note_id,created_at) SELECT ?,?,?,? WHERE EXISTS(SELECT 1 FROM learning_lessons WHERE program_id=? AND id=?) AND EXISTS(SELECT 1 FROM daily_notes_workspace WHERE id=?)")
            .bind(program_id)
            .bind(&lesson_id)
            .bind(&note_id)
            .bind(created_at)
            .bind(program_id)
            .bind(&lesson_id)
            .bind(&note_id)
            .execute(&mut **tx)
            .await?;
    }
    // The lesson's module comes from the imported course, where it may have moved.
    for (
        conversation_id,
        lesson_id,
        section_index,
        section_title,
        selected_text,
        context,
        created_at,
    ) in saved.tangents
    {
        sqlx::query("INSERT OR IGNORE INTO learning_tangents(conversation_id,program_id,module_id,lesson_id,section_index,section_title,selected_text,context_message_count,created_at) SELECT ?,l.program_id,l.module_id,l.id,?,?,?,?,? FROM learning_lessons l WHERE l.program_id=? AND l.id=? AND EXISTS(SELECT 1 FROM conversations WHERE id=?)")
            .bind(&conversation_id)
            .bind(section_index)
            .bind(&section_title)
            .bind(&selected_text)
            .bind(context)
            .bind(created_at)
            .bind(program_id)
            .bind(&lesson_id)
            .bind(&conversation_id)
            .execute(&mut **tx)
            .await?;
    }
    for (conversation_id, lesson_id) in saved.tutor_chats {
        sqlx::query("UPDATE conversations SET program_id=?,lesson_id=(SELECT id FROM learning_lessons WHERE program_id=? AND id=?) WHERE id=?")
            .bind(program_id)
            .bind(program_id)
            .bind(&lesson_id)
            .bind(&conversation_id)
            .execute(&mut **tx)
            .await?;
    }
    if let Some((audit, web_search, consent_at, provider)) = saved.verifier {
        sqlx::query("UPDATE learning_programs SET verifier_audit=?,verifier_web_search=?,verifier_consent_at=?,verifier_consent_provider=? WHERE id=?")
            .bind(audit)
            .bind(web_search)
            .bind(consent_at)
            .bind(provider)
            .bind(program_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Captures a point-in-time read snapshot of the replaced course and compresses
/// plus fsyncs its durable backup outside any `WriteTx`, returning both the
/// state stamp observed in that snapshot and the written backup record.
async fn capture_backup_outside_write_tx(
    database: &Database,
    managed_dir: &Path,
    preview_id: &str,
    program_id: &str,
) -> Result<(Option<[u8; 32]>, Option<BackupExportRecord>)> {
    let mut read = database.begin_read().await?;
    require_pending_preview(&mut read, preview_id).await?;
    if guards::active_job_exists(&mut read, program_id).await? {
        return Err(invalid(guards::PREPARING));
    }
    let exists = sqlx::query_scalar::<_, i64>("SELECT 1 FROM learning_programs WHERE id=?")
        .bind(program_id)
        .fetch_optional(&mut *read)
        .await?;
    if exists.is_none() {
        read.commit().await?;
        return Ok((None, None));
    }
    require_recoverable_on(&mut read, program_id).await?;
    let state_stamp = program_state_stamp(&mut read, program_id).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let request = ExportLearningPackRequestDto {
        operation_id: uuid::Uuid::new_v4().to_string(),
        program_id: program_id.into(),
        options: LearningPackExportOptionsDto {
            include_evidence: true,
            include_practical_artifacts: true,
            include_source_bodies: true,
            source_body_redistribution_confirmed: true,
        },
    };
    let snapshot = export::snapshot_on(&mut read, program_id, &request.options).await?;
    read.commit().await?;

    let (bytes, manifest) =
        tokio::task::spawn_blocking(move || encode_learning_pack_with_manifest(snapshot))
            .await
            .map_err(|error| {
                lattice_core::shared::error::AppError::InternalError(format!(
                    "Learning pack backup compression task failed: {error}"
                ))
            })??;
    let path = managed_path(managed_dir, &format!("backup-{id}")).await?;
    atomic_write(&path, &bytes).await?;
    Ok((
        Some(state_stamp),
        Some(BackupExportRecord {
            id,
            program_id: program_id.into(),
            payload_hash: hash(&request)?,
            operation_id: request.operation_id,
            format_version: i64::from(manifest.version),
            root_sha256: manifest.root_sha256.clone(),
            destination_path: path.to_string_lossy().into_owned(),
            privacy_manifest_json: json_string(&manifest.privacy)?,
            entry_manifest_json: json_string(&manifest.entries)?,
            manifest_json: json_string(&manifest)?,
            created_at: now(),
        }),
    ))
}

fn hash_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(text) => {
            hasher.update([1u8]);
            hasher.update((text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        None => hasher.update([0u8]),
    }
}

fn hash_opt_i64(hasher: &mut Sha256, value: Option<i64>) {
    match value {
        Some(v) => {
            hasher.update([1u8]);
            hasher.update(v.to_le_bytes());
        }
        None => hasher.update([0u8]),
    }
}

/// Fast metadata-and-content digest of a program's live database state without
/// loading source `full_text` blobs. Detects in-place edits even when
/// `learning_programs.revision` is not bumped.
async fn program_state_stamp(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let program = sqlx::query(
        "SELECT title,goal,status,revision,prior_knowledge,minutes_per_session,course_depth,model_name,current_lesson_id,created_at,verifier_audit,verifier_web_search,verifier_consent_at,verifier_consent_provider FROM learning_programs WHERE id=?",
    )
    .bind(program_id)
    .fetch_optional(&mut *connection)
    .await?;
    if let Some(r) = program {
        for col in [
            "title",
            "goal",
            "status",
            "prior_knowledge",
            "model_name",
            "verifier_audit",
        ] {
            hash_opt_str(&mut hasher, Some(r.get::<String, _>(col).as_str()));
        }
        for col in [
            "course_depth",
            "current_lesson_id",
            "verifier_consent_provider",
        ] {
            hash_opt_str(&mut hasher, r.get::<Option<String>, _>(col).as_deref());
        }
        for col in [
            "revision",
            "minutes_per_session",
            "created_at",
            "verifier_web_search",
        ] {
            hash_opt_i64(&mut hasher, Some(r.get::<i64, _>(col)));
        }
        hash_opt_i64(&mut hasher, r.get::<Option<i64>, _>("verifier_consent_at"));
    }

    for r in sqlx::query(
        "SELECT id,ordinal,title,summary,outcomes_json,prerequisite_ids_json,project_json FROM learning_modules WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        for col in [
            "id",
            "title",
            "summary",
            "outcomes_json",
            "prerequisite_ids_json",
            "project_json",
        ] {
            hash_opt_str(&mut hasher, Some(r.get::<String, _>(col).as_str()));
        }
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("ordinal")));
    }

    for r in sqlx::query(
        "SELECT id,module_id,ordinal,title,objective,estimated_minutes,preparation,completed,curriculum_state,replacement_lesson_id FROM learning_lessons WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        for col in ["id", "module_id", "title", "objective", "preparation", "curriculum_state"] {
            hash_opt_str(&mut hasher, Some(r.get::<String, _>(col).as_str()));
        }
        hash_opt_str(
            &mut hasher,
            r.get::<Option<String>, _>("replacement_lesson_id")
                .as_deref(),
        );
        for col in ["ordinal", "estimated_minutes", "completed"] {
            hash_opt_i64(&mut hasher, Some(r.get::<i64, _>(col)));
        }
    }

    for r in sqlx::query(
        "SELECT b.lesson_id,b.ordinal,b.kind,b.title,b.body,b.source_ids_json,b.rubric_json FROM learning_blocks b JOIN learning_lessons l ON l.id=b.lesson_id WHERE l.program_id=? ORDER BY b.lesson_id,b.ordinal",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        for col in ["lesson_id", "kind", "title", "body", "source_ids_json", "rubric_json"] {
            hash_opt_str(&mut hasher, Some(r.get::<String, _>(col).as_str()));
        }
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("ordinal")));
    }

    for r in sqlx::query(
        "SELECT id,revision,updated_at,active_version_id,pending_version_id,deleted_at FROM learning_source_library WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("id").as_str()));
        hash_opt_str(
            &mut hasher,
            r.get::<Option<String>, _>("active_version_id").as_deref(),
        );
        hash_opt_str(
            &mut hasher,
            r.get::<Option<String>, _>("pending_version_id").as_deref(),
        );
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("revision")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("updated_at")));
        hash_opt_i64(&mut hasher, r.get::<Option<i64>, _>("deleted_at"));
    }

    for r in sqlx::query(
        "SELECT id,source_id,version_number,content_sha256,length(full_text) AS full_len,snapshot_hash FROM learning_source_versions WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        for col in ["id", "source_id", "content_sha256"] {
            hash_opt_str(&mut hasher, Some(r.get::<String, _>(col).as_str()));
        }
        hash_opt_str(
            &mut hasher,
            r.get::<Option<String>, _>("snapshot_hash").as_deref(),
        );
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("version_number")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("full_len")));
    }

    for r in sqlx::query(
        "SELECT id,status,revision,updated_at FROM learning_practical_activities WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("id").as_str()));
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("status").as_str()));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("revision")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("updated_at")));
    }

    for r in sqlx::query(
        "SELECT id,status,completed_at FROM learning_practical_runs WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("id").as_str()));
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("status").as_str()));
        hash_opt_i64(&mut hasher, r.get::<Option<i64>, _>("completed_at"));
    }

    for r in sqlx::query(
        "SELECT id,status,revision,updated_at,submitted_at FROM learning_simulation_sessions WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("id").as_str()));
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("status").as_str()));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("revision")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("updated_at")));
        hash_opt_i64(&mut hasher, r.get::<Option<i64>, _>("submitted_at"));
    }

    for r in sqlx::query(
        "SELECT id,revision,updated_at FROM learning_canvases WHERE program_id=? ORDER BY id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("id").as_str()));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("revision")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("updated_at")));
    }

    for r in sqlx::query(
        "SELECT lesson_id,state,revision,updated_at FROM learning_lesson_reviews WHERE program_id=? ORDER BY lesson_id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    {
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("lesson_id").as_str()));
        hash_opt_str(&mut hasher, Some(r.get::<String, _>("state").as_str()));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("revision")));
        hash_opt_i64(&mut hasher, Some(r.get::<i64, _>("updated_at")));
    }

    const AUX_COUNTERS: &[&str] = &[
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_sources WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_source_refresh_checks WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_source_selectors WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_outcome_definitions WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_evidence_events WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_follow_up_recommendations WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_simulation_turns WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM learning_canvas_snapshots WHERE program_id=?",
        "SELECT COUNT(*),COALESCE(MAX(d.rowid),0) FROM learning_block_deep_dives d JOIN learning_lessons l ON l.id=d.lesson_id WHERE l.program_id=?",
    ];
    for &sql in AUX_COUNTERS {
        let (count, max_rowid): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(program_id)
            .fetch_one(&mut *connection)
            .await?;
        hasher.update(count.to_le_bytes());
        hasher.update(max_rowid.to_le_bytes());
    }

    for spec in BANK_TABLES
        .iter()
        .chain(EVIDENCE_TABLES)
        .chain(REVIEW_TABLES)
    {
        let sql = format!(
            "SELECT COUNT(*),COALESCE(MAX(rowid),0) FROM {} WHERE {}",
            spec.table, spec.filter
        );
        let (count, max_rowid): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(program_id)
            .fetch_one(&mut *connection)
            .await?;
        hasher.update(count.to_le_bytes());
        hasher.update(max_rowid.to_le_bytes());
    }

    Ok(hasher.finalize().into())
}
