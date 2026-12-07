//! The deep dives saved beside a lesson's sections. A deep dive is never part
//! of a section: saving one leaves the section and the course's content
//! revision as they were.
//!
//! A deep dive is written from a section's title and verified text, and is
//! kept with the hash of both. It is valid while its section still hashes to
//! it, so it goes out of use when the section is edited and also when the
//! section's claims are reopened, restored or re-judged without an edit, and
//! comes back into use when the section returns to what it was written from.
//! A stale row stays stored until a new deep dive replaces it or the lesson is
//! reset.
use super::verified_text::verified_sections_in;
use super::*;
use crate::lessons::ready_lesson::deepening::{deepenable_text, section_sha256};

/// A deep dive to save for the section the learner saw.
pub struct NewDeepDive<'a> {
    pub program_id: &'a str,
    pub lesson_id: &'a str,
    pub section_index: u32,
    /// The hash of the section's title and verified text the deep dive was
    /// written from, as [`section_sha256`] gives it.
    pub section_sha256: &'a str,
    pub content: &'a str,
    pub source_ids: &'a [String],
}

/// A deep dive as stored, with the hash of the section it was written from.
pub(super) struct StoredDeepDive {
    section_index: u32,
    deep_dive: LearningDeepDiveDto,
    section_sha256: String,
}

/// The deep dive `row` holds.
fn stored_of(row: &SqliteRow) -> Result<StoredDeepDive> {
    let section_index = u32::try_from(row.get::<i64, _>("ordinal"))
        .map_err(|_| AppError::Database("Invalid deep dive section".into()))?;
    Ok(StoredDeepDive {
        section_index,
        deep_dive: LearningDeepDiveDto {
            content: row.get("content"),
            source_ids: decode(row.get("source_ids_json"))?,
        },
        section_sha256: row.get("section_sha256"),
    })
}

/// The deep dives of every lesson of `program_id`, by lesson, in section order.
pub(super) async fn stored_in(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashMap<String, Vec<StoredDeepDive>>> {
    let rows = sqlx::query(
        "SELECT d.* FROM learning_block_deep_dives d \
         JOIN learning_lessons l ON l.id=d.lesson_id \
         WHERE l.program_id=? ORDER BY d.lesson_id, d.ordinal",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?;
    let mut by_lesson: HashMap<String, Vec<StoredDeepDive>> = HashMap::new();
    for row in &rows {
        by_lesson
            .entry(row.get("lesson_id"))
            .or_default()
            .push(stored_of(row)?);
    }
    Ok(by_lesson)
}

/// The deep dives of lesson `lesson_id`, in section order.
pub(super) async fn stored_for(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<Vec<StoredDeepDive>> {
    sqlx::query("SELECT * FROM learning_block_deep_dives WHERE lesson_id=? ORDER BY ordinal")
        .bind(lesson_id)
        .fetch_all(&mut *connection)
        .await?
        .iter()
        .map(stored_of)
        .collect()
}

/// The deep dives of `stored` that are still valid for a lesson's sections
/// `blocks`, whose verified text is `verified`, one for each: those whose
/// stored hash is the hash of their section's current title and verified
/// text. The one place a saved deep dive is read as text, so what a reader
/// gets is never written from a section that has since changed.
pub(super) fn valid(
    stored: Vec<StoredDeepDive>,
    blocks: &[LearningBlockDto],
    verified: &[String],
) -> Vec<LearningSectionDeepDiveDto> {
    stored
        .into_iter()
        .filter(|dive| {
            let at = usize::try_from(dive.section_index).ok();
            at.and_then(|at| blocks.get(at).zip(verified.get(at)))
                .is_some_and(|(block, text)| {
                    dive.section_sha256 == section_sha256(&block.title, text)
                })
        })
        .map(|dive| LearningSectionDeepDiveDto {
            section_index: dive.section_index,
            deep_dive: dive.deep_dive,
        })
        .collect()
}

/// Section `section_index` of lesson `lesson_id` as `connection` holds it,
/// with its verified text; `None` when the lesson has no such section.
async fn current_section_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
    section_index: u32,
) -> Result<Option<(LearningBlockDto, String)>> {
    let blocks = blocks_in(connection, lesson_id).await?;
    let verified = verified_sections_in(connection, lesson_id, &blocks).await?;
    Ok(usize::try_from(section_index)
        .ok()
        .and_then(|at| blocks.into_iter().zip(verified).nth(at)))
}

/// Saves `content` as the deep dive of section `section_index`, written from
/// the section that hashes to `section_sha256`, replacing the one it had. The
/// only statement that writes a deep dive.
async fn put_in(
    tx: &mut WriteTx,
    lesson_id: &str,
    section_index: u32,
    deep_dive: &LearningDeepDiveDto,
    section_sha256: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO learning_block_deep_dives(lesson_id, ordinal, content, source_ids_json, section_sha256, updated_at) \
         VALUES(?, ?, ?, ?, ?, ?) \
         ON CONFLICT(lesson_id, ordinal) DO UPDATE SET \
           content = excluded.content, \
           source_ids_json = excluded.source_ids_json, \
           section_sha256 = excluded.section_sha256, \
           updated_at = excluded.updated_at",
    )
    .bind(lesson_id)
    .bind(i64::from(section_index))
    .bind(&deep_dive.content)
    .bind(json(&deep_dive.source_ids)?)
    .bind(section_sha256)
    .bind(crate::persistence::now())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Saves `deep_dive` for section `section_index` of lesson `lesson_id` as
/// written from the section as `tx` now holds it: for a deep dive that arrives
/// with its lesson rather than from a request that read the section.
pub(crate) async fn put_current_in(
    tx: &mut WriteTx,
    lesson_id: &str,
    section_index: u32,
    deep_dive: &LearningDeepDiveDto,
) -> Result<()> {
    let (block, verified) = current_section_in(&mut *tx, lesson_id, section_index)
        .await?
        .ok_or_else(|| {
            AppError::InvalidInput("A deep dive is on a section the lesson lacks.".into())
        })?;
    let written_from = section_sha256(&block.title, &verified);
    put_in(tx, lesson_id, section_index, deep_dive, &written_from).await
}

/// The refusal of a deep dive whose lesson or section is no longer there.
fn section_gone() -> AppError {
    AppError::NotFound("The section to deepen is no longer there.".into())
}

impl LearningRepository {
    /// Saves `deep_dive` for its section, replacing the one it had. Refused
    /// when the section cannot take one now, or no longer has the title and
    /// verified text the deep dive was written from.
    pub async fn save_block_deep_dive(&self, deep_dive: &NewDeepDive<'_>) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let found: Option<(String, String)> = sqlx::query_as(
            "SELECT p.status, l.preparation \
             FROM learning_programs p \
             JOIN learning_lessons l ON l.program_id = p.id \
             WHERE l.id = ? AND p.id = ?",
        )
        .bind(deep_dive.lesson_id)
        .bind(deep_dive.program_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((status, preparation)) = found else {
            return Err(section_gone());
        };
        let Some((block, verified)) =
            current_section_in(&mut tx, deep_dive.lesson_id, deep_dive.section_index).await?
        else {
            return Err(section_gone());
        };
        let text = deepenable_text(
            parse_status(&status)?,
            parse_prep(&preparation)?,
            &block.kind,
            &verified,
        )?;
        if section_sha256(&block.title, text) != deep_dive.section_sha256 {
            return Err(AppError::Conflict(
                "This section changed while the deep dive was generating; try again.".into(),
            ));
        }
        put_in(
            &mut tx,
            deep_dive.lesson_id,
            deep_dive.section_index,
            &LearningDeepDiveDto {
                content: deep_dive.content.to_owned(),
                source_ids: deep_dive.source_ids.to_vec(),
            },
            deep_dive.section_sha256,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
