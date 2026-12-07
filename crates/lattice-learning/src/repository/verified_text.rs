//! A lesson's text as far as its claims are verified, read with the lesson's
//! verification policy: the one text that a ready lesson, and with it a deep
//! dive, a response critique and the tutor, and a quiz written from the
//! lesson, work from.
use super::*;
use crate::content_verification::verified_text::{verified_bodies, CodeFences};
use crate::content_verification::{LessonVerificationReport, UnverifiedPolicy};
use crate::lessons::claim_reviews::repository::{ledgers_in, LessonScope};
use lattice_core::domain::learning::claim_review::Ledger;
use std::collections::HashSet;

/// The verification policy of a lesson from what is stored of it: its claim
/// ledger once that holds claims, else its verification report, else one that
/// holds no claim back.
fn policy_of(ledger: Option<&Ledger>, report_json: Option<&str>) -> Result<UnverifiedPolicy> {
    if let Some(ledger) = ledger.filter(|ledger| !ledger.claims.is_empty()) {
        return Ok(UnverifiedPolicy::from_ledger(ledger));
    }
    Ok(report_json
        .map(LessonVerificationReport::from_saved)
        .transpose()?
        .map_or_else(UnverifiedPolicy::default, |report| {
            UnverifiedPolicy::from_report(&report)
        }))
}

/// The verification policy of each lesson in `scope` that has a claim review
/// or a verification report, by lesson id, read in one query per table. A
/// lesson absent from the map holds no claim back.
pub(crate) async fn policies_in(
    connection: &mut SqliteConnection,
    scope: LessonScope<'_>,
) -> Result<HashMap<String, UnverifiedPolicy>> {
    let ledgers = Box::pin(ledgers_in(connection, scope)).await?;
    // Built from the scope's constant condition alone.
    let reports: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT lesson_id,report_json FROM learning_lesson_verifications WHERE {}",
        scope.holds("lesson_id")
    )))
    .bind(scope.id())
    .fetch_all(&mut *connection)
    .await?;
    let reports: HashMap<String, String> = reports.into_iter().collect();
    let lessons: HashSet<&String> = ledgers.keys().chain(reports.keys()).collect();
    lessons
        .into_iter()
        .map(|lesson_id| {
            let policy = policy_of(
                ledgers.get(lesson_id),
                reports.get(lesson_id).map(String::as_str),
            )?;
            Ok((lesson_id.clone(), policy))
        })
        .collect()
}

/// The verification policy of lesson `lesson_id`, as [`policies_in`] reads it.
pub(crate) async fn policy_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<UnverifiedPolicy> {
    Ok(policies_in(connection, LessonScope::Lesson(lesson_id))
        .await?
        .remove(lesson_id)
        .unwrap_or_default())
}

/// The verified text of each of `blocks`, the sections of lesson `lesson_id`
/// as (section index, body), read with the lesson's policy; `code` says
/// whether code blocks stay. A lesson with no sections has no text, and its
/// policy is not read.
pub(crate) async fn verified_block_bodies_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
    blocks: &[(usize, String)],
    code: CodeFences,
) -> Result<Vec<String>> {
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let policy = policy_in(connection, lesson_id).await?;
    Ok(verified_bodies(&policy, blocks, code))
}

/// The text of each of `blocks` in order, read with `policy`: as far as its
/// claims are verified, with its code blocks as written.
pub(super) fn verified_sections_with_policy(
    policy: &UnverifiedPolicy,
    blocks: &[LearningBlockDto],
) -> Vec<String> {
    if blocks.is_empty() {
        return Vec::new();
    }
    let bodies: Vec<(usize, String)> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (index, block.body.clone()))
        .collect();
    verified_bodies(policy, &bodies, CodeFences::Keep)
}

/// The text of each of `blocks`, the sections of lesson `lesson_id` in order,
/// as a reader sees it: as far as its claims are verified, with its code
/// blocks as written.
pub(super) async fn verified_sections_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
    blocks: &[LearningBlockDto],
) -> Result<Vec<String>> {
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let policy = policy_in(connection, lesson_id).await?;
    Ok(verified_sections_with_policy(&policy, blocks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lessons::claim_reviews::repository::append_for_test_in;
    use crate::lessons::ready_lesson::deepening::section_sha256;
    use crate::tests::{fixture, pool};
    use lattice_core::domain::learning::claim_review::{
        Actor, ClaimEvent, ClaimId, ClaimLocation, EventProvenance, UnitKind, UnverifiedReason,
    };
    use serde_json::json;

    const VERIFIED_SENTENCE: &str = "Yeast ferments sugar into carbon dioxide.";
    const UNVERIFIED_SENTENCE: &str = "Every loaf needs twenty-four hours at ten degrees.";

    fn block(title: &str, body: &str) -> LearningBlockDto {
        LearningBlockDto::new(
            LearningBlockKind::Explanation,
            title.into(),
            body.into(),
            Vec::new(),
            Vec::new(),
        )
    }

    async fn insert_blocks(
        pool: &sqlx::SqlitePool,
        lesson_id: &str,
        blocks: &[LearningBlockDto],
    ) -> Result<()> {
        sqlx::query("UPDATE learning_lessons SET preparation='ready' WHERE id=?")
            .bind(lesson_id)
            .execute(pool)
            .await?;
        for (ordinal, block) in blocks.iter().enumerate() {
            sqlx::query(
                "INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json,rubric_json) \
                 VALUES(?,?,?,?,?,?,?)",
            )
            .bind(lesson_id)
            .bind(ordinal as i64)
            .bind(block.kind.as_str())
            .bind(&block.title)
            .bind(&block.body)
            .bind("[]")
            .bind("[]")
            .execute(pool)
            .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn get_on_batches_policies_identically_across_claim_reviews_fallback_reports_and_plain_lessons(
    ) -> Result<()> {
        let pool = pool().await?;
        let db = Database::new(pool.clone());
        let repo = LearningRepository::new(db.clone());
        let mut program = fixture();
        program.summary.status = LearningProgramStatus::Active;
        // Add a third lesson so one program exercises all three policy paths at once.
        let extra = LearningLessonDto {
            id: uuid::Uuid::new_v4().to_string(),
            title: "Plain lesson".into(),
            objective: "Read without verification records".into(),
            estimated_minutes: 10,
            preparation: LearningPreparation::Outline,
            blocks: Vec::new(),
            deepenable: Vec::new(),
            deep_dives: Vec::new(),
            completed: false,
        };
        program.modules[0].lessons.push(extra);
        repo.create(&program).await?;

        let program_id = program.summary.id.clone();
        let ledger_lesson = program.modules[0].lessons[0].id.clone();
        let report_lesson = program.modules[0].lessons[1].id.clone();
        let plain_lesson = program.modules[0].lessons[2].id.clone();

        let mixed_body = format!("{VERIFIED_SENTENCE} {UNVERIFIED_SENTENCE}");
        insert_blocks(
            &pool,
            &ledger_lesson,
            &[
                block("Fermentation", &mixed_body),
                block("Unsupported only", UNVERIFIED_SENTENCE),
            ],
        )
        .await?;
        insert_blocks(
            &pool,
            &report_lesson,
            &[
                block("Fallback verified", VERIFIED_SENTENCE),
                block("Fallback unsupported", UNVERIFIED_SENTENCE),
            ],
        )
        .await?;
        insert_blocks(
            &pool,
            &plain_lesson,
            &[block("Plain section", VERIFIED_SENTENCE)],
        )
        .await?;

        // Lesson 1: claim ledger leaves sentence 2 unverified in block 0, and the only sentence
        // unverified in block 1 (making block 1 non-deepenable).
        {
            let mut tx = db.begin_write().await?;
            sqlx::query(
                "INSERT INTO jobs (id, kind, subject_id, operation_id, payload_hash, status, requested_json, progress_current, progress_total, progress_message, created_at) \
                 VALUES ('job-1', 'learning.lesson_preparation', ?, 'op-1', 'h', 'pending', '{}', 0, 1, 'Waiting', 1)",
            )
            .bind(&program_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) \
                 VALUES(?,?,'job-1','ready',1,'sha','m',1,1)",
            )
            .bind(&ledger_lesson)
            .bind(&program_id)
            .execute(&mut *tx)
            .await?;
            let provenance = EventProvenance {
                actor: Actor::Machine,
                at: 1,
                job_id: None,
                app_version: "test".into(),
                checker_model: None,
            };
            for (unit, body) in [(0usize, mixed_body.as_str()), (1usize, UNVERIFIED_SENTENCE)] {
                let claim_id = ClaimId(uuid::Uuid::new_v4().to_string());
                append_for_test_in(
                    &mut tx,
                    &ledger_lesson,
                    &claim_id,
                    provenance.clone(),
                    ClaimEvent::Extracted {
                        location: ClaimLocation::locate(
                            unit,
                            UnitKind::Block,
                            "body",
                            UNVERIFIED_SENTENCE,
                            body,
                        ),
                        statement: UNVERIFIED_SENTENCE.into(),
                    },
                )
                .await?;
                append_for_test_in(
                    &mut tx,
                    &ledger_lesson,
                    &claim_id,
                    provenance.clone(),
                    ClaimEvent::PublishedUnverified {
                        reason: UnverifiedReason::Unsupported,
                    },
                )
                .await?;
            }
            tx.commit().await?;
        }

        // Lesson 2: fallback verification report (no claim ledger rows) marks block 1 unsupported.
        let report = json!({
            "policy": "lesson-evidence-v21",
            "lesson_id": report_lesson,
            "content_sha256": "fixture",
            "checker_model": "fixture",
            "checked_at": 1,
            "sources": [],
            "coverage": [],
            "coverage_audit": [],
            "findings": [{
                "unit": 1,
                "quote": UNVERIFIED_SENTENCE,
                "statement": UNVERIFIED_SENTENCE,
                "verdict": "unsupported",
                "reason": "no source",
                "evidence": [],
                "supporting_quote": null
            }],
            "executions": [],
            "issues": [],
            "retrieval_mode": "hybrid",
            "embedding_model": null,
            "unexecuted_languages": []
        });
        sqlx::query(
            "INSERT INTO learning_lesson_verifications(lesson_id,program_id,policy,content_sha256,report_json,checked_at) \
             VALUES(?,?,?,?,?,1)",
        )
        .bind(&report_lesson)
        .bind(&program_id)
        .bind("lesson-evidence-v21")
        .bind("fixture")
        .bind(report.to_string())
        .execute(&pool)
        .await?;

        // Save valid deep dives on section 0 of each lesson (computed from each section's verified text).
        for (lesson_id, title, content) in [
            (&ledger_lesson, "Fermentation", "Ledger deep dive"),
            (&report_lesson, "Fallback verified", "Report deep dive"),
            (&plain_lesson, "Plain section", "Plain deep dive"),
        ] {
            repo.save_block_deep_dive(&NewDeepDive {
                program_id: &program_id,
                lesson_id,
                section_index: 0,
                section_sha256: &section_sha256(title, VERIFIED_SENTENCE),
                content,
                source_ids: &[],
            })
            .await?;
        }

        // Also store a stale deep dive row on plain_lesson section 0 won't work since PK is (lesson_id, ordinal);
        // insert a stale deep dive row on ledger_lesson section 1 directly to verify it is filtered out.
        sqlx::query(
            "INSERT INTO learning_block_deep_dives(lesson_id, ordinal, content, source_ids_json, section_sha256, updated_at) \
             VALUES(?, 1, 'Stale dive', '[]', 'wrong-sha', 1)",
        )
        .bind(&ledger_lesson)
        .execute(&pool)
        .await?;

        let loaded = repo.get(&program_id).await?;
        let lessons = &loaded.modules[0].lessons;

        // Lesson 1 (claim reviews): only block 0 is deepenable, only section 0's deep dive is valid.
        assert_eq!(lessons[0].deepenable, vec![0]);
        assert_eq!(lessons[0].deep_dives.len(), 1);
        assert_eq!(lessons[0].deep_dives[0].section_index, 0);
        assert_eq!(
            lessons[0].deep_dives[0].deep_dive.content,
            "Ledger deep dive"
        );

        // Lesson 2 (fallback verification report): only block 0 is deepenable, valid deep dive kept.
        assert_eq!(lessons[1].deepenable, vec![0]);
        assert_eq!(lessons[1].deep_dives.len(), 1);
        assert_eq!(lessons[1].deep_dives[0].section_index, 0);
        assert_eq!(
            lessons[1].deep_dives[0].deep_dive.content,
            "Report deep dive"
        );

        // Lesson 3 (neither): block 0 is deepenable, valid deep dive kept.
        assert_eq!(lessons[2].deepenable, vec![0]);
        assert_eq!(lessons[2].deep_dives.len(), 1);
        assert_eq!(lessons[2].deep_dives[0].section_index, 0);
        assert_eq!(
            lessons[2].deep_dives[0].deep_dive.content,
            "Plain deep dive"
        );

        // Cross-check every lesson against single-lesson ready_lesson (which uses policy_in).
        for lesson in lessons {
            let ready = repo
                .ready_lesson(&program_id, &lesson.id, "reading it")
                .await?;
            let ready_dives: Vec<(u32, String)> = ready
                .sections()
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.deep_dive.as_ref().map(|d| (i as u32, d.content.clone())))
                .collect();
            let batch_dives: Vec<(u32, String)> = lesson
                .deep_dives
                .iter()
                .map(|d| (d.section_index, d.deep_dive.content.clone()))
                .collect();
            assert_eq!(batch_dives, ready_dives);
        }
        Ok(())
    }
}
