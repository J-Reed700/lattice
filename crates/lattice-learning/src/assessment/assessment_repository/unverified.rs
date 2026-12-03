//! Guards quiz-bank authoring and quiz draws against lesson claims that are
//! unverified (`no_source`, `unsupported`, `contradicted`, or still unsettled).
use super::bank::{lesson_questions_in, CandidateReviewStatus, LessonQuestionScope};
use crate::content_verification::{LessonVerificationReport, UnverifiedClaim, UnverifiedPolicy};
use crate::lessons::claim_reviews::repository::load_in;
use crate::persistence::decode;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::WriteTx;
use lattice_core::shared::text::same_text::{self, overlaps};
use lattice_core::shared::text::segmentation::{code_fences, sentences};
use lattice_core::shared::text::{contains_word, WordCase};
use sqlx::{Row, SqliteConnection};
use std::collections::{HashMap, HashSet};

fn strip_unverified_sentences(body: &str, claims: &[UnverifiedClaim]) -> String {
    let fences = code_fences(body);
    if (claims.is_empty() && fences.is_empty()) || body.trim().is_empty() {
        return body.to_owned();
    }
    let sentence_spans = sentences(body);
    if sentence_spans.is_empty() {
        if !fences.is_empty() {
            return String::new();
        }
        let covered = claims
            .iter()
            .any(|c| c.span.is_some() || quote_matches_sentence(body, &c.quote));
        return if covered {
            String::new()
        } else {
            body.to_owned()
        };
    }

    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    let mut skipped_since_kept = false;
    for (start, end) in sentence_spans {
        let Some(text) = body.get(start..end) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let in_fence = fences
            .iter()
            .any(|fence| overlaps((start, end), (fence.whole().start, fence.whole().end)));
        let blocked = in_fence
            || claims.iter().any(|claim| {
                let span = claim
                    .span
                    .and_then(|s| valid_claim_span(body, s, &claim.quote));
                span.is_some_and(|s| overlaps((start, end), s))
                    || quote_matches_sentence(trimmed, &claim.quote)
            });
        if blocked {
            skipped_since_kept = true;
            continue;
        }
        if let Some(last_end) = prev_end {
            let fence_between = fences
                .iter()
                .any(|fence| overlaps((last_end, start), (fence.whole().start, fence.whole().end)));
            if skipped_since_kept || fence_between {
                out.push_str("\n\n\n");
            } else if let Some(between) = body.get(last_end..start) {
                out.push_str(between);
            } else {
                out.push(' ');
            }
        }
        out.push_str(text);
        prev_end = Some(end);
        skipped_since_kept = false;
    }
    out
}

async fn policy_for_lesson_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<Option<UnverifiedPolicy>> {
    let ledger = Box::pin(load_in(connection, lesson_id)).await?;
    if !ledger.claims.is_empty() {
        return Ok(Some(UnverifiedPolicy::from_ledger(&ledger)));
    }
    let report_json: Option<String> = sqlx::query_scalar(
        "SELECT report_json FROM learning_lesson_verifications WHERE lesson_id=? ORDER BY checked_at DESC LIMIT 1",
    )
    .bind(lesson_id)
    .fetch_optional(&mut *connection)
    .await?;
    report_json
        .as_deref()
        .map(decode::<LessonVerificationReport>)
        .transpose()?
        .map(|report| UnverifiedPolicy::from_report(&report))
        .map_or(Ok(None), |policy| Ok(Some(policy)))
}

fn filter_blocks_with_policy(policy: &UnverifiedPolicy, blocks: &[(usize, String)]) -> Vec<String> {
    let by_block = policy.unverified_block_claims(blocks.len());
    let counts = policy.block_claim_counts(blocks.len());
    let filtered: Vec<String> = blocks
        .iter()
        .map(|(ordinal, body)| match by_block.get(ordinal) {
            Some(_)
                if counts
                    .get(ordinal)
                    .copied()
                    .unwrap_or_default()
                    .is_ungrounded_dominated() =>
            {
                String::new()
            }
            Some(claims) => strip_unverified_sentences(body, claims),
            None => strip_unverified_sentences(body, &[]),
        })
        .collect();
    if filtered.iter().any(|body| !body.trim().is_empty()) {
        return filtered;
    }
    blocks
        .iter()
        .map(|(ordinal, body)| match by_block.get(ordinal) {
            Some(claims) => strip_unverified_sentences(body, claims),
            None => strip_unverified_sentences(body, &[]),
        })
        .collect()
}

/// Filters `learning_blocks` bodies for `lesson_id`, removing every sentence
/// whose verification claim is `no_source`/unverified or unsettled.
pub(super) async fn verified_block_bodies_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
    blocks: &[(usize, String)],
) -> Result<Vec<String>> {
    Box::pin(verified_block_bodies_inner(connection, lesson_id, blocks)).await
}

async fn verified_block_bodies_inner(
    connection: &mut SqliteConnection,
    lesson_id: &str,
    blocks: &[(usize, String)],
) -> Result<Vec<String>> {
    if let Some(policy) = policy_for_lesson_in(connection, lesson_id).await? {
        return Ok(filter_blocks_with_policy(&policy, blocks));
    }
    Ok(blocks
        .iter()
        .map(|(_, body)| strip_unverified_sentences(body, &[]))
        .collect())
}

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

    let lesson_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM learning_lessons WHERE program_id=?")
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?;

    let mut unverified_questions: HashSet<(String, usize)> = HashSet::new();
    let mut unverified_quotes: HashMap<String, Vec<String>> = HashMap::new();

    for lesson_id in lesson_ids {
        let block_count = block_counts.get(&lesson_id).copied().unwrap_or(0);
        let Some(policy) = policy_for_lesson_in(connection, &lesson_id).await? else {
            continue;
        };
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
            let block_rows: Vec<(i64, String)> =
                sqlx::query_as("SELECT ordinal, body FROM learning_blocks WHERE lesson_id=?")
                    .bind(&lesson_id)
                    .fetch_all(&mut *connection)
                    .await?;
            for (ordinal, body) in block_rows {
                if usize::try_from(ordinal)
                    .ok()
                    .is_some_and(|idx| poisoned_blocks.contains(&idx))
                {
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

fn valid_claim_span(body: &str, span: (usize, usize), quote: &str) -> Option<(usize, usize)> {
    let (cs, ce) = span;
    if cs >= ce || ce > body.len() || !body.is_char_boundary(cs) || !body.is_char_boundary(ce) {
        return None;
    }
    let slice = body.get(cs..ce)?;
    quote_matches_sentence(slice, quote).then_some(span)
}

fn quote_matches_folded(text: &str, quote: &str, allow_short_word: bool) -> bool {
    let text = text.trim();
    let quote = quote.trim();
    if text.is_empty() || quote.is_empty() {
        return false;
    }
    let folded_text = same_text::fold(text);
    let folded_quote = same_text::fold(quote);
    if folded_text.is_empty() || folded_quote.is_empty() {
        return false;
    }
    folded_text == folded_quote
        || (quote.chars().count() >= same_text::MIN_QUOTE_CHARS
            && same_text::find(text, quote).is_some())
        || (text.chars().count() >= same_text::MIN_QUOTE_CHARS
            && same_text::find(quote, text).is_some())
        || (allow_short_word && contains_word(&folded_text, &folded_quote, WordCase::Sensitive))
}

fn quote_matches_sentence(text: &str, quote: &str) -> bool {
    quote_matches_folded(text, quote, true)
}

fn quote_taints_bank_item(source_quote: &str, unverified_quote: &str) -> bool {
    quote_matches_folded(source_quote, unverified_quote, false)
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
