//! Writers for every section of an imported pack, in the order the import
//! runs them. Each takes the importing transaction and the
//! identifier map; nothing here decides whether a section is imported.
use super::{
    canvas_entries::CanvasPackSnapshot,
    entries::{ImportScope, SECTION_ROWS},
    invalid, json_string, parse,
    remap::{remap, remap_json_field, remap_refs},
    source_entries::SourceHistorySnapshot,
    validation::validate_source_id,
    value_i64, value_option_str, value_str,
};
use crate::references::trust::pack::SourceTrustPackEntry;
use crate::{
    dto::{LearningPreparation, LearningProgramDto, LearningProgramStatus},
    pack::{
        sections::{
            source_body_path, EVIDENCE_ENTRY, FOLLOW_UP_ENTRY, LESSON_STATE_ENTRY, OUTCOMES_ENTRY,
            SOURCE_SELECTORS_ENTRY,
        },
        DecodedLearningPack,
    },
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::WriteTx;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

fn enum_label<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_value(value)
        .map_err(|e| AppError::Serialization(e.to_string()))?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("Pack contains an invalid enum value."))
}

/// Multi-row `VALUES` insert chunked to stay within SQLite's bind-parameter
/// protocol bound (`SQLITE_MAX_BIND_PARAMS`), avoiding row-by-row writes in `WriteTx`.
macro_rules! batch_insert {
    ($tx:expr, $prefix:expr, $cols:expr, $rows:expr, |$b:ident, $row:ident| $body:block) => {{
        let rows = $rows;
        if !rows.is_empty() {
            let batch_size =
                (crate::portability::pack_repository::evidence_tables::SQLITE_MAX_BIND_PARAMS
                    / usize::max($cols, 1))
                .max(1);
            for chunk in rows.chunks(batch_size) {
                let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new($prefix);
                query.push_values(chunk, |mut $b, $row| $body);
                query.build().execute(&mut **$tx).await?;
            }
        }
    }};
}

mod practical;
pub(super) use practical::{insert_practical_snapshot, remap_practical};

/// Write every section, in the order of `SECTION_ROWS`.
pub(super) async fn run(tx: &mut WriteTx, scope: &ImportScope<'_>) -> Result<()> {
    for rows in SECTION_ROWS {
        tracing::debug!(section = ?rows.section(), "importing pack section");
        rows.insert(tx, scope).await?;
    }
    Ok(())
}

pub(super) async fn insert_program(
    tx: &mut WriteTx,
    program: &LearningProgramDto,
    map: &HashMap<String, String>,
) -> Result<()> {
    let summary = &program.summary;
    let status = match summary.status {
        LearningProgramStatus::Draft => "draft",
        LearningProgramStatus::Active => "active",
    };
    sqlx::query("INSERT INTO learning_programs(id,title,goal,status,revision,prior_knowledge,minutes_per_session,course_depth,model_name,current_lesson_id,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&summary.id).bind(&summary.title).bind(&summary.goal).bind(status).bind(summary.revision).bind(&program.prior_knowledge).bind(program.minutes_per_session).bind(program.course_depth.map(crate::dto::LearningCourseDepth::as_str)).bind(&program.model_name).bind(&summary.current_lesson_id).bind(summary.created_at).execute(&mut **tx).await?;

    let mut module_rows = Vec::with_capacity(program.modules.len());
    let mut lesson_rows = Vec::new();
    let mut block_rows = Vec::new();
    for (mi, module) in program.modules.iter().enumerate() {
        module_rows.push((
            &module.id,
            mi as i64,
            &module.title,
            &module.summary,
            json_string(&module.outcomes)?,
            json_string(&module.prerequisite_module_ids)?,
            json_string(&module.project)?,
        ));
        for (li, lesson) in module.lessons.iter().enumerate() {
            lesson_rows.push((
                &lesson.id,
                &module.id,
                li as i64,
                &lesson.title,
                &lesson.objective,
                lesson.estimated_minutes,
                if lesson.preparation == LearningPreparation::Ready {
                    "ready"
                } else {
                    "outline"
                },
                i64::from(lesson.completed),
            ));
            for (bi, block) in lesson.blocks.iter().enumerate() {
                let mut sources = block.source_ids.clone();
                remap_refs(map, &mut sources);
                block_rows.push((
                    &lesson.id,
                    bi as i64,
                    block.kind.as_str(),
                    &block.title,
                    &block.body,
                    json_string(&sources)?,
                    json_string(&block.rubric)?,
                ));
            }
        }
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_modules(id,program_id,ordinal,title,summary,outcomes_json,prerequisite_ids_json,project_json) ",
        8,
        &module_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(&summary.id)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(r.3)
                .push_bind(&r.4)
                .push_bind(&r.5)
                .push_bind(&r.6);
        }
    );
    batch_insert!(
        tx,
        "INSERT INTO learning_lessons(id,program_id,module_id,ordinal,title,objective,estimated_minutes,preparation,completed) ",
        9,
        &lesson_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(&summary.id)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(r.3)
                .push_bind(r.4)
                .push_bind(r.5)
                .push_bind(r.6)
                .push_bind(r.7);
        }
    );
    batch_insert!(
        tx,
        "INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json,rubric_json) ",
        7,
        &block_rows,
        |b, r| {
            b.push_bind(r.0)
                .push_bind(r.1)
                .push_bind(r.2)
                .push_bind(r.3)
                .push_bind(r.4)
                .push_bind(&r.5)
                .push_bind(&r.6);
        }
    );
    batch_insert!(
        tx,
        "INSERT INTO learning_sources(id,program_id,title,url,excerpt,acquired_at) ",
        6,
        &program.sources,
        |b, source| {
            b.push_bind(&source.id)
                .push_bind(&summary.id)
                .push_bind(&source.title)
                .push_bind(&source.url)
                .push_bind(&source.excerpt)
                .push_bind(source.acquired_at);
        }
    );
    Ok(())
}

pub(super) async fn insert_lesson_states(
    tx: &mut WriteTx,
    program_id: &str,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
) -> Result<()> {
    if let Some(bytes) = pack.entries.get(LESSON_STATE_ENTRY) {
        let states: Vec<serde_json::Value> = parse(bytes)?;
        for mut state in states {
            remap_json_field(&mut state, "lessonId", map)?;
            remap_json_field(&mut state, "replacementLessonId", map)?;
            let lesson = value_str(&state, "lessonId")?;
            let status = value_str(&state, "state")?;
            if !matches!(
                status,
                "outline" | "ready" | "completed" | "skipped" | "replaced" | "challenged"
            ) {
                return Err(invalid("Pack lesson curriculum state is invalid."));
            }
            sqlx::query("UPDATE learning_lessons SET curriculum_state=?,replacement_lesson_id=? WHERE program_id=? AND id=?")
                .bind(status).bind(state.get("replacementLessonId").filter(|v|!v.is_null()).and_then(serde_json::Value::as_str)).bind(program_id).bind(lesson).execute(&mut **tx).await?;
        }
    }
    Ok(())
}

pub(super) async fn insert_outcomes(
    tx: &mut WriteTx,
    program_id: &str,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
) -> Result<()> {
    let Some(bytes) = pack.entries.get(OUTCOMES_ENTRY) else {
        return Ok(());
    };
    let rows: Vec<serde_json::Value> = parse(bytes)?;
    let mut prepared = Vec::with_capacity(rows.len());
    for row in rows {
        let old_id = value_str(&row, "id")?;
        let id = remap(map, old_id);
        let module = value_option_str(&row, "moduleId")?.map(|v| remap(map, &v));
        let lesson = value_option_str(&row, "lessonId")?.map(|v| remap(map, &v));
        let title = value_str(&row, "title")?.to_owned();
        let description = value_str(&row, "description")?.to_owned();
        let ordinal = value_i64(&row, "ordinal")?;
        let created = value_i64(&row, "createdAt")?;
        if title.trim().is_empty() || ordinal < 0 {
            return Err(invalid("Pack outcome metadata is invalid."));
        }
        prepared.push((id, module, lesson, title, description, ordinal, created));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_outcome_definitions(id,program_id,module_id,lesson_id,title,description,ordinal,created_at) ",
        8,
        &prepared,
        |b, r| {
            b.push_bind(&r.0)
                .push_bind(program_id)
                .push_bind(&r.1)
                .push_bind(&r.2)
                .push_bind(&r.3)
                .push_bind(&r.4)
                .push_bind(r.5)
                .push_bind(r.6);
        }
    );
    Ok(())
}

pub(super) async fn insert_canvas_snapshot(
    tx: &mut WriteTx,
    program_id: &str,
    snapshot: &mut CanvasPackSnapshot,
    map: &HashMap<String, String>,
) -> Result<()> {
    let mut canvas_rows = Vec::with_capacity(snapshot.canvases.len());
    for row in &mut snapshot.canvases {
        remap_json_field(row, "id", map)?;
        remap_json_field(row, "lessonId", map)?;
        let scene = value_str(row, "sceneJson")?.to_owned();
        let _: serde_json::Value = parse(scene.as_bytes())?;
        let count = value_i64(row, "elementCount")?;
        let revision = value_i64(row, "revision")?;
        if count < 0 || revision < 0 {
            return Err(invalid("Pack canvas data is invalid."));
        }
        canvas_rows.push((
            value_str(row, "id")?.to_owned(),
            row.get("lessonId")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            value_str(row, "title")?.to_owned(),
            value_str(row, "description")?.to_owned(),
            scene,
            count,
            revision,
            value_i64(row, "createdAt")?,
            value_i64(row, "updatedAt")?,
        ));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_canvases(id,program_id,lesson_id,title,description,scene_json,element_count,revision,created_at,updated_at) ",
        10,
        &canvas_rows,
        |b, r| {
            b.push_bind(&r.0)
                .push_bind(program_id)
                .push_bind(&r.1)
                .push_bind(&r.2)
                .push_bind(&r.3)
                .push_bind(&r.4)
                .push_bind(r.5)
                .push_bind(r.6)
                .push_bind(r.7)
                .push_bind(r.8);
        }
    );
    let mut snapshot_rows = Vec::with_capacity(snapshot.snapshots.len());
    for row in &mut snapshot.snapshots {
        remap_json_field(row, "id", map)?;
        remap_json_field(row, "canvasId", map)?;
        let scene = value_str(row, "sceneJson")?.to_owned();
        let _: serde_json::Value = parse(scene.as_bytes())?;
        snapshot_rows.push((
            value_str(row, "id")?.to_owned(),
            value_str(row, "canvasId")?.to_owned(),
            value_str(row, "name")?.to_owned(),
            value_str(row, "title")?.to_owned(),
            value_str(row, "description")?.to_owned(),
            scene,
            value_i64(row, "elementCount")?,
            value_i64(row, "canvasRevision")?,
            value_i64(row, "createdAt")?,
        ));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_canvas_snapshots(id,program_id,canvas_id,name,title,description,scene_json,element_count,canvas_revision,created_at) ",
        10,
        &snapshot_rows,
        |b, r| {
            b.push_bind(&r.0)
                .push_bind(program_id)
                .push_bind(&r.1)
                .push_bind(&r.2)
                .push_bind(&r.3)
                .push_bind(&r.4)
                .push_bind(&r.5)
                .push_bind(r.6)
                .push_bind(r.7)
                .push_bind(r.8);
        }
    );
    Ok(())
}
pub(super) async fn insert_events(
    tx: &mut WriteTx,
    program_id: &str,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
) -> Result<()> {
    if let Some(bytes) = pack.entries.get(EVIDENCE_ENTRY) {
        let rows: Vec<serde_json::Value> = parse(bytes)?;
        let mut prepared = Vec::with_capacity(rows.len());
        for row in rows {
            let id = remap(map, value_str(&row, "id")?);
            let outcome = value_option_str(&row, "outcomeId")?.map(|v| remap(map, &v));
            let source_kind = value_str(&row, "sourceKind")?.to_owned();
            let source_id = remap(map, value_str(&row, "sourceId")?);
            let dimension = value_str(&row, "dimension")?.to_owned();
            let result = value_str(&row, "result")?.to_owned();
            let score = row
                .get("score")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_f64);
            let observation = value_str(&row, "observation")?.to_owned();
            let quote = value_option_str(&row, "evidenceQuote")?;
            let assistance = value_str(&row, "assistance")?.to_owned();
            let observed = value_i64(&row, "observedAt")?;
            if !matches!(
                source_kind.as_str(),
                "practice" | "assessment" | "recall" | "practical" | "simulation" | "manual"
            ) || !matches!(
                dimension.as_str(),
                "recall" | "explanation" | "application" | "transfer"
            ) || !matches!(
                result.as_str(),
                "observed" | "not_observed" | "uncertain" | "not_assessed"
            ) || score.is_some_and(|v| !(0.0..=1.0).contains(&v))
            {
                return Err(invalid("Pack evidence record is invalid."));
            }
            prepared.push((
                id,
                outcome,
                source_kind,
                source_id,
                dimension,
                result,
                score,
                observation,
                quote,
                assistance,
                observed,
            ));
        }
        batch_insert!(
            tx,
            "INSERT INTO learning_evidence_events(id,program_id,outcome_id,source_kind,source_id,dimension,result,score,observation,evidence_quote,assistance_json,observed_at) ",
            12,
            &prepared,
            |b, r| {
                b.push_bind(&r.0)
                    .push_bind(program_id)
                    .push_bind(&r.1)
                    .push_bind(&r.2)
                    .push_bind(&r.3)
                    .push_bind(&r.4)
                    .push_bind(&r.5)
                    .push_bind(r.6)
                    .push_bind(&r.7)
                    .push_bind(&r.8)
                    .push_bind(&r.9)
                    .push_bind(r.10);
            }
        );
    }
    Ok(())
}

pub(super) async fn insert_follow_ups(
    tx: &mut WriteTx,
    program_id: &str,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
) -> Result<()> {
    if let Some(bytes) = pack.entries.get(FOLLOW_UP_ENTRY) {
        let rows: Vec<serde_json::Value> = parse(bytes)?;
        let mut prepared = Vec::with_capacity(rows.len());
        for row in rows {
            let id = remap(map, value_str(&row, "id")?);
            let outcome = value_option_str(&row, "outcomeId")?.map(|v| remap(map, &v));
            let reason = value_str(&row, "reasonCode")?.to_owned();
            let explanation = value_str(&row, "explanation")?.to_owned();
            let kind = value_str(&row, "actionKind")?.to_owned();
            let action = value_option_str(&row, "actionRef")?.map(|v| remap(map, &v));
            let status = value_str(&row, "status")?.to_owned();
            let evidence_json = value_str(&row, "evidenceEventIds")?;
            let mut evidence: Vec<String> = parse(evidence_json.as_bytes())?;
            remap_refs(map, &mut evidence);
            let created = value_i64(&row, "createdAt")?;
            let decided = row
                .get("decidedAt")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_i64);
            if !matches!(
                reason.as_str(),
                "missed_outcome"
                    | "assisted_success"
                    | "low_transfer"
                    | "stale_evidence"
                    | "uncertain_grade"
            ) || !matches!(
                kind.as_str(),
                "lesson" | "practice" | "assessment" | "recall" | "practical"
            ) || !matches!(
                status.as_str(),
                "pending" | "accepted" | "dismissed" | "completed"
            ) {
                return Err(invalid("Pack follow-up record is invalid."));
            }
            prepared.push((
                id,
                outcome,
                reason,
                explanation,
                kind,
                action,
                status,
                json_string(&evidence)?,
                created,
                decided,
            ));
        }
        batch_insert!(
            tx,
            "INSERT INTO learning_follow_up_recommendations(id,program_id,outcome_id,reason_code,explanation,action_kind,action_ref,status,evidence_event_ids_json,created_at,decided_at) ",
            11,
            &prepared,
            |b, r| {
                b.push_bind(&r.0)
                    .push_bind(program_id)
                    .push_bind(&r.1)
                    .push_bind(&r.2)
                    .push_bind(&r.3)
                    .push_bind(&r.4)
                    .push_bind(&r.5)
                    .push_bind(&r.6)
                    .push_bind(&r.7)
                    .push_bind(r.8)
                    .push_bind(r.9);
            }
        );
    }
    Ok(())
}

pub(super) async fn insert_source_workspace(
    tx: &mut WriteTx,
    program_id: &str,
    workspace: &crate::dto::LearningSourceWorkspaceDto,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
) -> Result<()> {
    for source in &workspace.sources {
        let source_id = remap(map, &source.id);
        let kind = match source.kind {
            crate::dto::LearningSourceKind::Web => "web",
            crate::dto::LearningSourceKind::Document => "document",
            crate::dto::LearningSourceKind::Pasted => "pasted",
        };
        let policy = match source.freshness_policy {
            crate::dto::LearningSourcePolicy::Fixed => "fixed",
            crate::dto::LearningSourcePolicy::Manual => "manual",
            crate::dto::LearningSourcePolicy::BeforeUse => "before_use",
        };
        // Who added a source is the pack author's record and travels with it
        // (claim review §5.2, §5.4).
        let added_by =
            lattice_core::domain::learning::claim_review::SourceAddedBy::from(source.added_by)
                .as_str();
        // A pack from before the mark has none: an outline page saved from
        // the web was found, as the migration reads a saved row.
        let outline = lattice_core::domain::learning::claim_review::SourceAddedBy::Outline.as_str();
        let found = source
            .found_by_search
            .unwrap_or(added_by == outline && kind == "web");
        sqlx::query("INSERT INTO learning_source_library(id,program_id,kind,origin,requested_url,freshness_policy,active_version_id,pending_version_id,revision,deleted_at,deletion_reason,created_at,updated_at,added_by,found_by_search) VALUES(?,?,?,?,?,?,NULL,NULL,?,?,?,?,?,?,?)")
            .bind(&source_id).bind(program_id).bind(kind).bind(&source.origin).bind(&source.requested_url).bind(policy).bind(source.revision).bind(source.deleted_at).bind(&source.deletion_reason).bind(source.created_at).bind(source.updated_at).bind(added_by).bind(found).execute(&mut **tx).await?;
        let mut restored_digests = HashSet::new();
        for version in &source.versions {
            validate_source_id(&version.id)?;
            let version_id = remap(map, &version.id);
            let body = pack.entries.get(&source_body_path(&version.id));
            let full_text = match body {
                Some(bytes) => std::str::from_utf8(bytes)
                    .map_err(|e| AppError::InvalidData(e.to_string()))?
                    .to_owned(),
                None => version.excerpt.clone(),
            };
            let content_digest = sha256_hex(&full_text);
            if body.is_none() && !restored_digests.insert(content_digest.clone()) {
                return Err(invalid("Two source versions have the same available excerpt. Include licensed full source bodies to preserve both immutable versions."));
            }
            if body.is_some() && version.content_sha256 != content_digest {
                return Err(invalid(
                    "A source body does not match its declared content digest.",
                ));
            }
            let restored_word_count = full_text.split_whitespace().count() as i64;
            let extraction = if body.is_some() {
                version.extraction_version.clone()
            } else {
                "pack_excerpt".into()
            };
            let truncated = body.is_none() || version.truncated;
            // A frozen page is a file on the computer that captured it, not in
            // the pack: keep its hash only where this computer has the page,
            // so elsewhere the source is captured again rather than shown as
            // frozen with nothing behind it.
            sqlx::query("INSERT INTO learning_source_versions(id,program_id,source_id,version_number,title,publisher,requested_url,resolved_url,full_text,excerpt,content_sha256,word_count,truncated,extraction_version,acquired_at,snapshot_hash) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,(SELECT sha256 FROM web_page_snapshots WHERE status='ready' AND sha256=? LIMIT 1))")
                .bind(&version_id).bind(program_id).bind(&source_id).bind(version.version_number).bind(&version.title).bind(&version.publisher).bind(&source.requested_url).bind(&version.resolved_url).bind(&full_text).bind(&version.excerpt).bind(if body.is_some(){version.content_sha256.clone()}else{content_digest}).bind(restored_word_count).bind(truncated as i64).bind(extraction).bind(version.acquired_at).bind(&version.snapshot_hash).execute(&mut **tx).await?;
        }
        let active = source.active_version_id.as_deref().map(|id| remap(map, id));
        let pending = source
            .pending_version_id
            .as_deref()
            .map(|id| remap(map, id));
        sqlx::query("UPDATE learning_source_library SET active_version_id=?,pending_version_id=? WHERE id=? AND program_id=?")
            .bind(active).bind(pending).bind(&source_id).bind(program_id).execute(&mut **tx).await?;
    }
    Ok(())
}

/// A pack's trust rows, after the source versions they hang from.
pub(super) async fn insert_source_trust(
    tx: &mut WriteTx,
    program_id: &str,
    rows: SourceTrustPackEntry,
    map: &HashMap<String, String>,
) -> Result<()> {
    rows.check()?;
    rows.remapped(program_id, |id| remap(map, id))
        .write(tx, program_id)
        .await
}

pub(super) async fn insert_source_history(
    tx: &mut WriteTx,
    program_id: &str,
    history: &mut SourceHistorySnapshot,
    map: &HashMap<String, String>,
) -> Result<()> {
    let mut rows = Vec::with_capacity(history.checks.len());
    for check in &mut history.checks {
        remap_json_field(check, "operationId", map)?;
        remap_json_field(check, "sourceId", map)?;
        remap_json_field(check, "pendingVersionId", map)?;
        let status = value_str(check, "status")?.to_owned();
        if !matches!(status.as_str(), "unchanged" | "update_available" | "failed") {
            return Err(invalid("Pack source check status is invalid."));
        }
        rows.push((
            value_str(check, "operationId")?.to_owned(),
            value_str(check, "sourceId")?.to_owned(),
            status,
            value_i64(check, "checkedAt")?,
            check
                .get("activeDigest")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            check
                .get("pendingVersionId")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            check
                .get("message")
                .filter(|v| !v.is_null())
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        ));
    }
    batch_insert!(
        tx,
        "INSERT INTO learning_source_refresh_checks(operation_id,program_id,source_id,status,checked_at,active_digest,pending_version_id,message) ",
        8,
        &rows,
        |b, r| {
            b.push_bind(&r.0)
                .push_bind(program_id)
                .push_bind(&r.1)
                .push_bind(&r.2)
                .push_bind(r.3)
                .push_bind(&r.4)
                .push_bind(&r.5)
                .push_bind(&r.6);
        }
    );
    Ok(())
}

pub(super) async fn insert_selectors(
    tx: &mut WriteTx,
    program_id: &str,
    pack: &DecodedLearningPack,
    map: &HashMap<String, String>,
    remaps_ids: bool,
) -> Result<()> {
    if let Some(bytes) = pack.entries.get(SOURCE_SELECTORS_ENTRY) {
        let selectors: Vec<serde_json::Value> = parse(bytes)?;
        let mut rows = Vec::with_capacity(selectors.len());
        for selector in selectors {
            let old_source = selector
                .get("sourceId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid("Pack selector has no source ID."))?;
            let old_version = selector
                .get("sourceVersionId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid("Pack selector has no version ID."))?;
            let source_id = remap(map, old_source);
            let version_id = remap(map, old_version);
            let body_included = pack.entries.contains_key(&source_body_path(old_version));
            let old_status = selector
                .get("status")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| invalid("Pack selector has an invalid status."))?;
            if !matches!(
                old_status,
                "exact" | "contextual" | "ambiguous" | "not_found"
            ) {
                return Err(invalid("Pack selector has an invalid status."));
            }
            let status = if body_included {
                old_status.to_owned()
            } else {
                "not_found".to_owned()
            };
            let exact = selector
                .get("exactText")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| invalid("Pack selector has no exact text."))?
                .to_owned();
            let prefix = selector
                .get("prefixText")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| invalid("Pack selector has no prefix text."))?
                .to_owned();
            let suffix = selector
                .get("suffixText")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| invalid("Pack selector has no suffix text."))?
                .to_owned();
            let start = if body_included {
                selector
                    .get("startByte")
                    .and_then(serde_json::Value::as_i64)
            } else {
                None
            };
            let end = if body_included {
                selector.get("endByte").and_then(serde_json::Value::as_i64)
            } else {
                None
            };
            let candidate_count = if body_included {
                selector
                    .get("candidateCount")
                    .and_then(serde_json::Value::as_i64)
                    .ok_or_else(|| invalid("Pack selector has an invalid candidate count."))?
            } else {
                0
            };
            let created_at = selector
                .get("createdAt")
                .and_then(serde_json::Value::as_i64)
                .ok_or_else(|| invalid("Pack selector has an invalid timestamp."))?;
            if candidate_count < 0
                || (matches!(status.as_str(), "exact" | "contextual") && candidate_count < 1)
                || (status == "not_found" && candidate_count != 0)
                || start.is_some_and(|v| v < 0)
                || end.is_some_and(|v| v < 0)
                || matches!(status.as_str(), "exact" | "contextual")
                    && start.zip(end).is_none_or(|(s, e)| e <= s)
            {
                return Err(invalid("Pack selector offsets are invalid."));
            }
            let selector_id = if remaps_ids {
                uuid::Uuid::new_v4().to_string()
            } else {
                selector
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| invalid("Pack selector has no ID."))?
                    .to_owned()
            };
            rows.push((
                selector_id,
                source_id,
                version_id,
                exact,
                prefix,
                suffix,
                start,
                end,
                candidate_count,
                status,
                created_at,
            ));
        }
        batch_insert!(
            tx,
            "INSERT INTO learning_source_selectors(id,program_id,source_id,source_version_id,exact_text,prefix_text,suffix_text,start_byte,end_byte,candidate_count,status,created_at) ",
            12,
            &rows,
            |b, r| {
                b.push_bind(&r.0)
                    .push_bind(program_id)
                    .push_bind(&r.1)
                    .push_bind(&r.2)
                    .push_bind(&r.3)
                    .push_bind(&r.4)
                    .push_bind(&r.5)
                    .push_bind(r.6)
                    .push_bind(r.7)
                    .push_bind(r.8)
                    .push_bind(&r.9)
                    .push_bind(r.10);
            }
        );
    }
    Ok(())
}
