//! SQL persistence for Learning Studio. Domain orchestration never issues SQL.
use super::dto::*;
use super::persistence::{decode, encode as json};
use super::recall::{
    study_dto::{StudyCardDto, StudyCardFormat, StudySourceDto},
    study_repository::StudyRepository,
};
use super::references::trust::capture;
use super::references::trust::repository::capture::compare_all;
use crate::content_verification::UnverifiedPolicy;
use crate::lessons::claim_reviews::repository::LessonScope;
use crate::lessons::ready_lesson::deepening;
use crate::lessons::ready_lesson::ensure_accepted;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::{Database, WriteTx};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};
use std::collections::HashMap;

pub(crate) mod deep_dives;
mod memory;
#[cfg(test)]
mod memory_tests;
mod outline_draft;
mod progress;
mod ready_lesson;
mod tangents;
pub(crate) mod verified_text;

pub use deep_dives::NewDeepDive;
pub(crate) use memory::ensure_memory_resources;
pub use memory::lesson_note_draft;

/// Refuses work in a course that is not accepted, or not there. `doing`
/// completes the refusal: "Accept this course before {doing}."
pub(crate) async fn require_accepted_course(
    conn: &mut SqliteConnection,
    program_id: &str,
    doing: &str,
) -> Result<()> {
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM learning_programs WHERE id=?")
            .bind(program_id)
            .fetch_optional(&mut *conn)
            .await?;
    let status = status
        .as_deref()
        .map(parse_status)
        .transpose()?
        .ok_or_else(|| AppError::NotFound("Learning program not found.".into()))?;
    ensure_accepted(status, doing)
}

fn status(v: LearningProgramStatus) -> &'static str {
    v.as_str()
}
fn prep(v: LearningPreparation) -> &'static str {
    v.as_str()
}
fn parse_status(s: &str) -> Result<LearningProgramStatus> {
    LearningProgramStatus::parse(s)
}
fn parse_prep(s: &str) -> Result<LearningPreparation> {
    LearningPreparation::parse(s)
}
fn parse_block(s: &str) -> Result<LearningBlockKind> {
    LearningBlockKind::parse(s)
        .ok_or_else(|| AppError::Database("Invalid learning block kind".into()))
}
fn parse_course_depth(s: Option<&str>) -> Result<Option<LearningCourseDepth>> {
    match s {
        None => Ok(None),
        Some(raw) => LearningCourseDepth::parse(raw)
            .map(Some)
            .ok_or_else(|| AppError::Database("Invalid learning course depth".into())),
    }
}

/// Course `id`'s row; refused when there is no such course.
async fn program_row(connection: &mut SqliteConnection, id: &str) -> Result<SqliteRow> {
    sqlx::query("SELECT * FROM learning_programs WHERE id=?")
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or_else(|| AppError::NotFound("Learning program not found".into()))
}

/// The section a `learning_blocks` row holds.
fn block_of(row: &SqliteRow) -> Result<LearningBlockDto> {
    Ok(LearningBlockDto::new(
        parse_block(row.get("kind"))?,
        row.get("title"),
        row.get("body"),
        decode(row.get("source_ids_json"))?,
        decode(row.get("rubric_json"))?,
    ))
}

/// The sections of lesson `lesson_id`, in order.
async fn blocks_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<Vec<LearningBlockDto>> {
    sqlx::query("SELECT * FROM learning_blocks WHERE lesson_id=? ORDER BY ordinal")
        .bind(lesson_id)
        .fetch_all(&mut *connection)
        .await?
        .iter()
        .map(block_of)
        .collect()
}

/// The lesson a `learning_lessons` row holds, in a course whose status is
/// `course_status`, with its sections `blocks`, the deep dives `stored` for
/// them, and its verification `policy`; and the verified text of each of its
/// sections, one for each. The one place a lesson is put together from what is
/// stored of it.
fn lesson_on(
    row: &SqliteRow,
    course_status: LearningProgramStatus,
    blocks: Vec<LearningBlockDto>,
    stored: Vec<deep_dives::StoredDeepDive>,
    policy: &UnverifiedPolicy,
) -> Result<(LearningLessonDto, Vec<String>)> {
    let id: String = row.get("id");
    let preparation = parse_prep(row.get("preparation"))?;
    let verified = verified_text::verified_sections_with_policy(policy, &blocks);
    let deepenable = deepening::deepenable(course_status, preparation, &blocks, &verified)?;
    let still_valid = deep_dives::valid(stored, &blocks, &verified);
    let lesson = LearningLessonDto {
        id,
        title: row.get("title"),
        objective: row.get("objective"),
        estimated_minutes: row.get("estimated_minutes"),
        preparation,
        blocks,
        deepenable,
        deep_dives: still_valid,
        completed: row.get::<i64, _>("completed") != 0,
    };
    Ok((lesson, verified))
}

#[derive(Clone)]
pub struct LearningRepository {
    db: Database,
}

impl LearningRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn active_sources(&self, program_id: &str) -> Result<Vec<LearningSourceDto>> {
        super::source_library::LearningSourceLibraryRepository::new(self.db.clone())
            .prepare_sources(program_id)
            .await
    }

    pub async fn verification_sources(&self, program_id: &str) -> Result<Vec<LearningSourceDto>> {
        super::source_library::LearningSourceLibraryRepository::new(self.db.clone())
            .verification_sources(program_id)
            .await
    }

    pub async fn create(&self, program: &LearningProgramDto) -> Result<()> {
        self.create_with_references(program, &[]).await
    }

    pub async fn create_with_references(
        &self,
        program: &LearningProgramDto,
        references: &[super::sources::InitialReference],
    ) -> Result<()> {
        self.create_outline_draft(program, references, None).await
    }

    pub(super) async fn create_outline_draft(
        &self,
        program: &LearningProgramDto,
        references: &[super::sources::InitialReference],
        draft: Option<&super::outline_draft::OutlineDraft>,
    ) -> Result<()> {
        let s = &program.summary;
        let comparisons = compare_sources(&self.db, &s.id, &program.sources, references).await?;
        let mut tx = self.db.begin_write().await?;
        sqlx::query("INSERT INTO learning_programs(id,title,goal,status,revision,prior_knowledge,minutes_per_session,course_depth,model_name,current_lesson_id,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&s.id).bind(&s.title).bind(&s.goal).bind(status(s.status)).bind(s.revision).bind(&program.prior_knowledge).bind(program.minutes_per_session).bind(program.course_depth.map(LearningCourseDepth::as_str)).bind(&program.model_name).bind(&s.current_lesson_id).bind(s.created_at).execute(&mut *tx).await?;
        for (mi, m) in program.modules.iter().enumerate() {
            sqlx::query("INSERT INTO learning_modules(id,program_id,ordinal,title,summary,outcomes_json,prerequisite_ids_json,project_json) VALUES(?,?,?,?,?,?,?,?)")
                .bind(&m.id).bind(&s.id).bind(mi as i64).bind(&m.title).bind(&m.summary).bind(json(&m.outcomes)?).bind(json(&m.prerequisite_module_ids)?).bind(json(&m.project)?).execute(&mut *tx).await?;
            for (li, l) in m.lessons.iter().enumerate() {
                sqlx::query("INSERT INTO learning_lessons(id,program_id,module_id,ordinal,title,objective,estimated_minutes,preparation,completed) VALUES(?,?,?,?,?,?,?,?,?)")
                    .bind(&l.id).bind(&s.id).bind(&m.id).bind(li as i64).bind(&l.title).bind(&l.objective).bind(l.estimated_minutes).bind(prep(l.preparation)).bind(l.completed as i64).execute(&mut *tx).await?;
            }
        }
        for (source, comparison) in program.sources.iter().zip(&comparisons) {
            insert_source(
                &mut tx,
                &s.id,
                source,
                reference_of(references, source),
                comparison,
            )
            .await?;
        }
        if let Some(draft) = draft {
            super::outline_draft_repository::insert(&mut tx, program, draft).await?;
        }
        tx.commit().await.map_err(AppError::from)
    }

    pub async fn list(&self) -> Result<Vec<LearningProgramSummaryDto>> {
        let mut read = self.db.begin_read().await?;
        let rows=sqlx::query("SELECT p.*, (SELECT count(*) FROM learning_modules m WHERE m.program_id=p.id) module_count, (SELECT count(*) FROM learning_lessons l WHERE l.program_id=p.id) lesson_count, (SELECT count(*) FROM learning_lessons l WHERE l.program_id=p.id AND l.completed=1) completed_lessons FROM learning_programs p ORDER BY p.created_at DESC,p.id")
            .fetch_all(&mut *read).await?;
        read.commit().await?;
        rows.into_iter()
            .map(|r| {
                Ok(LearningProgramSummaryDto {
                    id: r.get("id"),
                    title: r.get("title"),
                    goal: r.get("goal"),
                    status: parse_status(r.get("status"))?,
                    revision: r.get("revision"),
                    module_count: r.get("module_count"),
                    lesson_count: r.get("lesson_count"),
                    completed_lessons: r.get("completed_lessons"),
                    current_lesson_id: r.get("current_lesson_id"),
                    created_at: r.get("created_at"),
                })
            })
            .collect()
    }

    pub async fn has_source_history(&self, program_id: &str) -> Result<bool> {
        let mut read = self.db.begin_read().await?;
        let found =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM learning_sources WHERE program_id=?)")
                .bind(program_id)
                .fetch_one(&mut *read)
                .await?;
        read.commit().await?;
        Ok(found)
    }

    pub async fn get(&self, id: &str) -> Result<LearningProgramDto> {
        let mut tx = self.db.begin_read().await?;
        let program = Self::get_on(&mut tx, id).await?;
        tx.commit().await?;
        Ok(program)
    }

    /// Read through the caller's snapshot, including when composing a pack export.
    pub(super) async fn get_on(
        connection: &mut SqliteConnection,
        id: &str,
    ) -> Result<LearningProgramDto> {
        let p = program_row(connection, id).await?;
        let course_status = parse_status(p.get("status"))?;
        let lessons = sqlx::query(
            "SELECT * FROM learning_lessons WHERE program_id=? ORDER BY module_id,ordinal",
        )
        .bind(id)
        .fetch_all(&mut *connection)
        .await?;
        // Batch children once per program instead of issuing two queries per lesson.
        let mut blocks_by_lesson: HashMap<String, Vec<LearningBlockDto>> = HashMap::new();
        for b in sqlx::query(
            "SELECT b.* FROM learning_blocks b \
             JOIN learning_lessons l ON l.id=b.lesson_id \
             WHERE l.program_id=? ORDER BY b.lesson_id,b.ordinal",
        )
        .bind(id)
        .fetch_all(&mut *connection)
        .await?
        {
            blocks_by_lesson
                .entry(b.get("lesson_id"))
                .or_default()
                .push(block_of(&b)?);
        }
        let mut stored_deep_dives = deep_dives::stored_in(connection, id).await?;
        let mut policies = verified_text::policies_in(connection, LessonScope::Program(id)).await?;
        let mut modules = Vec::new();
        for m in sqlx::query("SELECT * FROM learning_modules WHERE program_id=? ORDER BY ordinal")
            .bind(id)
            .fetch_all(&mut *connection)
            .await?
        {
            let mid: String = m.get("id");
            let mut ls = Vec::new();
            for l in lessons
                .iter()
                .filter(|l| l.get::<String, _>("module_id") == mid)
            {
                let lid: String = l.get("id");
                let (lesson, _) = lesson_on(
                    l,
                    course_status,
                    blocks_by_lesson.remove(&lid).unwrap_or_default(),
                    stored_deep_dives.remove(&lid).unwrap_or_default(),
                    &policies.remove(&lid).unwrap_or_default(),
                )?;
                ls.push(lesson);
            }
            modules.push(LearningModuleDto {
                id: mid,
                title: m.get("title"),
                summary: m.get("summary"),
                outcomes: decode(m.get("outcomes_json"))?,
                prerequisite_module_ids: decode(m.get("prerequisite_ids_json"))?,
                project: decode(m.get("project_json"))?,
                lessons: ls,
            });
        }
        let sources_query = format!(
            "SELECT s.* FROM learning_sources s WHERE s.program_id=? AND ( \
             EXISTS(SELECT 1 FROM learning_source_library l WHERE l.program_id=s.program_id AND l.active_version_id=s.id AND l.deleted_at IS NULL) \
             OR {}) ORDER BY s.rowid",
            crate::source_library::kept_by("s.id", "s.program_id")
        );
        // Built from the constants of the source library's list of citing tables alone.
        let sources = sqlx::query(sqlx::AssertSqlSafe(sources_query))
            .bind(id)
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .map(|r| LearningSourceDto {
                id: r.get("id"),
                title: r.get("title"),
                url: r.get("url"),
                excerpt: r.get("excerpt"),
                acquired_at: r.get("acquired_at"),
            })
            .collect();
        let module_count: i64 = modules.len() as i64;
        let lesson_count = modules.iter().map(|m| m.lessons.len() as i64).sum();
        let completed = modules
            .iter()
            .flat_map(|m| &m.lessons)
            .filter(|l| l.completed)
            .count() as i64;
        Ok(LearningProgramDto {
            outline_review: Self::outline_draft_on(connection, id)
                .await?
                .map(|draft| draft.review),
            summary: LearningProgramSummaryDto {
                id: p.get("id"),
                title: p.get("title"),
                goal: p.get("goal"),
                status: course_status,
                revision: p.get("revision"),
                module_count,
                lesson_count,
                completed_lessons: completed,
                current_lesson_id: p.get("current_lesson_id"),
                created_at: p.get("created_at"),
            },
            prior_knowledge: p.get("prior_knowledge"),
            minutes_per_session: p.get("minutes_per_session"),
            course_depth: parse_course_depth(
                p.get::<Option<String>, _>("course_depth").as_deref(),
            )?,
            model_name: p.get("model_name"),
            modules,
            sources,
        })
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM learning_programs WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

pub(super) fn reference_of<'a>(
    references: &'a [super::sources::InitialReference],
    source: &LearningSourceDto,
) -> Option<&'a super::sources::InitialReference> {
    references.iter().find(|r| r.source_id == source.id)
}

/// The text saved for a source: its capture's, else its preview.
fn source_text(
    source: &LearningSourceDto,
    reference: Option<&super::sources::InitialReference>,
) -> String {
    reference
        .map(|r| r.captured.text.as_str())
        .unwrap_or(&source.excerpt)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

/// Compares sources about to be saved together, one [`capture::Comparison`]
/// per source in order.
pub(super) async fn compare_sources(
    db: &Database,
    program_id: &str,
    sources: &[LearningSourceDto],
    references: &[super::sources::InitialReference],
) -> Result<Vec<capture::Comparison>> {
    let texts: Vec<String> = sources
        .iter()
        .map(|source| source_text(source, reference_of(references, source)))
        .collect();
    let versions: Vec<_> = sources
        .iter()
        .zip(&texts)
        .map(|(source, text)| capture::VersionText {
            source_id: &source.id,
            version_id: &source.id,
            text,
        })
        .collect();
    compare_all(db, program_id, &versions).await
}

pub(super) async fn insert_source(
    tx: &mut WriteTx,
    program_id: &str,
    source: &LearningSourceDto,
    reference: Option<&super::sources::InitialReference>,
    comparison: &capture::Comparison,
) -> Result<()> {
    let text = source_text(source, reference);
    let preview = source
        .excerpt
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    sqlx::query("INSERT INTO learning_sources(id,program_id,title,url,excerpt,acquired_at) VALUES(?,?,?,?,?,?)").bind(&source.id).bind(program_id).bind(source.title.trim()).bind(&source.url).bind(&preview).bind(source.acquired_at).execute(&mut **tx).await?;
    let kind = if source.url.is_some() {
        "web"
    } else {
        "document"
    };
    let origin = if source.url.is_some() {
        source.url.clone().unwrap_or_default()
    } else {
        source
            .id
            .split_once(':')
            .map(|(id, _)| id.to_owned())
            .unwrap_or_else(|| source.id.clone())
    };
    let origin = reference.map(|r| r.origin.clone()).unwrap_or(origin);
    let policy = if source.url.is_some() {
        "manual"
    } else {
        "fixed"
    };
    let requested_url = reference
        .and_then(|r| r.captured.requested_url.as_deref())
        .or(source.url.as_deref());
    let resolved_url = reference
        .and_then(|r| r.captured.resolved_url.as_deref())
        .or(source.url.as_deref());
    let digest = sha256_hex(&text);
    sqlx::query("INSERT INTO learning_source_library(id,program_id,kind,origin,requested_url,freshness_policy,active_version_id,pending_version_id,revision,created_at,updated_at,added_by,found_by_search) VALUES(?,?,?,?,?,?,?,NULL,0,?,?,?,?)")
        .bind(&source.id).bind(program_id).bind(kind).bind(origin).bind(requested_url).bind(policy).bind(&source.id).bind(source.acquired_at).bind(source.acquired_at).bind(lattice_core::domain::learning::claim_review::SourceAddedBy::Outline.as_str()).bind(reference.is_some_and(|r| r.found)).execute(&mut **tx).await?;
    let publisher = reference.and_then(|r| r.captured.publisher.as_deref());
    sqlx::query("INSERT INTO learning_source_versions(id,program_id,source_id,version_number,title,publisher,requested_url,resolved_url,full_text,excerpt,content_sha256,word_count,truncated,extraction_version,acquired_at) VALUES(?,?,?,1,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&source.id).bind(program_id).bind(&source.id).bind(source.title.trim()).bind(publisher).bind(requested_url).bind(resolved_url).bind(&text).bind(crate::references::sources::excerpt_of(&text)).bind(&digest).bind(text.split_whitespace().count() as i64).bind(reference.is_none() as i64).bind(reference.map(|r| r.captured.extraction_version.as_str()).unwrap_or("program_seed_bounded_v1")).bind(source.acquired_at).execute(&mut **tx).await?;
    let signals = reference.map_or_else(
        || capture::not_extracted(capture::SEED_WITHOUT_CAPTURE),
        |r| r.captured.signals.clone(),
    );
    let kind = if kind == "web" {
        LearningSourceKind::Web
    } else {
        LearningSourceKind::Document
    };
    let version = capture::CapturedVersion {
        program_id,
        source_id: &source.id,
        version_id: &source.id,
        kind: &kind,
        title: source.title.trim(),
        resolved_url,
        text: &text,
        acquired_at_ms: source.acquired_at,
    };
    capture::record(tx, &version, &signals, comparison).await?;
    Ok(())
}
