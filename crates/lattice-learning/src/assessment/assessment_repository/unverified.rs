//! Guards quiz-bank authoring and quiz draws against lesson claims that are
//! unverified (`no_source`, `unsupported`, `contradicted`, or still unsettled).
use super::bank::{lesson_questions_in, CandidateReviewStatus, LessonQuestionScope};
use crate::content_verification::verified_text::quotes_alike;
use crate::content_verification::UnverifiedPolicy;
use crate::lessons::claim_reviews::repository::{load_in, LessonScope};
use crate::repository::verified_text::policies_in;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::WriteTx;
use lattice_core::shared::text::same_text;
use lattice_core::shared::text::segmentation::sentences;
use sqlx::{Row, SqliteConnection};
use std::collections::{HashMap, HashSet};

/// Candidate IDs in `program_id` that depend on unverified/`no_source` claims:
/// - lesson seed questions whose unit (`blocks.len() + question_ordinal`) holds
///   any active unverified/unsettled claim;
/// - bank items whose `source_quote` matches any active unverified block quote
///   in their lesson.
pub(super) async fn unverified_candidates_in(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashSet<String>> {
    Box::pin(unverified_candidates_inner(connection, program_id)).await
}

async fn unverified_candidates_inner(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashSet<String>> {
    let block_counts: HashMap<String, usize> = sqlx::query_as::<_, (String, i64)>(
        "SELECT b.lesson_id, COUNT(*) FROM learning_blocks b JOIN learning_lessons l ON l.id=b.lesson_id WHERE l.program_id=? GROUP BY b.lesson_id",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .filter_map(|(lesson_id, count)| usize::try_from(count).ok().map(|n| (lesson_id, n)))
    .collect();

    let policies = policies_in(connection, LessonScope::Program(program_id)).await?;

    let mut unverified_questions: HashSet<(String, usize)> = HashSet::new();
    let mut unverified_quotes: HashMap<String, Vec<String>> = HashMap::new();
    let mut poisoned_blocks_by_lesson: HashMap<String, HashSet<usize>> = HashMap::new();

    for (lesson_id, policy) in policies {
        let block_count = block_counts.get(&lesson_id).copied().unwrap_or(0);
        for index in policy.unverified_question_indices(block_count) {
            unverified_questions.insert((lesson_id.clone(), index));
        }
        for quotes in policy.unverified_block_quotes(block_count).into_values() {
            unverified_quotes
                .entry(lesson_id.clone())
                .or_default()
                .extend(quotes);
        }
        let poisoned_blocks: HashSet<usize> = policy
            .block_claim_counts(block_count)
            .into_iter()
            .filter(|(_, counts)| counts.is_ungrounded_dominated())
            .map(|(unit, _)| unit)
            .collect();
        if !poisoned_blocks.is_empty() {
            poisoned_blocks_by_lesson.insert(lesson_id, poisoned_blocks);
        }
    }

    if !poisoned_blocks_by_lesson.is_empty() {
        let poisoned_lessons: Vec<&str> = poisoned_blocks_by_lesson
            .keys()
            .map(String::as_str)
            .collect();
        let block_rows: Vec<(String, i64, String)> = sqlx::query_as(
            "SELECT lesson_id, ordinal, body FROM learning_blocks \
             WHERE lesson_id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&poisoned_lessons)?)
        .fetch_all(&mut *connection)
        .await?;
        for (lesson_id, ordinal, body) in block_rows {
            if usize::try_from(ordinal).ok().is_some_and(|idx| {
                poisoned_blocks_by_lesson
                    .get(&lesson_id)
                    .is_some_and(|blocks| blocks.contains(&idx))
            }) {
                for (start, end) in sentences(&body) {
                    if let Some(piece) = body.get(start..end).map(str::trim) {
                        if piece.chars().count() >= same_text::MIN_QUOTE_CHARS {
                            unverified_quotes
                                .entry(lesson_id.clone())
                                .or_default()
                                .push(piece.to_owned());
                        }
                    }
                }
            }
        }
    }

    let mut held_back = HashSet::new();
    if !unverified_questions.is_empty() {
        for question in
            lesson_questions_in(connection, LessonQuestionScope::Program(program_id)).await?
        {
            if unverified_questions.contains(&(question.lesson_id, question.ordinal)) {
                held_back.insert(question.id);
            }
        }
    }

    if !unverified_quotes.is_empty() {
        let bank_rows = sqlx::query(
            "SELECT id, lesson_id, source_quote FROM learning_assessment_candidates WHERE program_id=? AND origin='bank' AND source_quote <> ''",
        )
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
        for row in bank_rows {
            let lesson_id: Option<String> = row.get("lesson_id");
            let source_quote: String = row.get("source_quote");
            let quote_matches = |quote: &String| quote_taints_bank_item(&source_quote, quote);
            let tainted = match lesson_id.as_deref() {
                Some(lid) => unverified_quotes
                    .get(lid)
                    .is_some_and(|quotes| quotes.iter().any(quote_matches)),
                None => unverified_quotes.values().flatten().any(quote_matches),
            };
            if tainted {
                held_back.insert(row.get("id"));
            }
        }
    }

    Ok(held_back)
}

/// Whether a bank item quoting `source_quote` rests on the unverified quote
/// `unverified_quote`.
fn quote_taints_bank_item(source_quote: &str, unverified_quote: &str) -> bool {
    quotes_alike(source_quote, unverified_quote)
}

/// Syncs `review_status` (`disputed` <-> `agreed`) on a lesson's own seeded
/// questions in `learning_assessment_candidates` against the lesson's current
/// claim ledger. Never changes structurally invalid `dropped` items.
pub(crate) async fn sync_disputed_questions_in(tx: &mut WriteTx, lesson_id: &str) -> Result<()> {
    Box::pin(sync_disputed_questions_inner(tx, lesson_id)).await
}

async fn sync_disputed_questions_inner(tx: &mut WriteTx, lesson_id: &str) -> Result<()> {
    let ledger = Box::pin(load_in(tx, lesson_id)).await?;
    if ledger.claims.is_empty() {
        return Ok(());
    }
    let block_count = usize::try_from(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM learning_blocks WHERE lesson_id=?")
            .bind(lesson_id)
            .fetch_one(&mut **tx)
            .await?,
    )
    .unwrap_or(0);
    let unverified_questions =
        UnverifiedPolicy::from_ledger(&ledger).unverified_question_indices(block_count);
    for question in lesson_questions_in(tx, LessonQuestionScope::Lesson(lesson_id)).await? {
        let is_unverified = unverified_questions.contains(&question.ordinal);
        let next = match (question.review_status, is_unverified) {
            (CandidateReviewStatus::Disputed, false) => Some(CandidateReviewStatus::Agreed),
            (CandidateReviewStatus::Agreed, true) => Some(CandidateReviewStatus::Disputed),
            _ => None,
        };
        if let Some(target_status) = next {
            super::bank::set_candidate_review_status_in(tx, &question.id, target_status).await?;
        }
    }
    Ok(())
}
