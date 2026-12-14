//! Canonical storage for decks, cards and review history.
use super::{
    recall_content::validate_content,
    recall_repository::card_text,
    schedule::{answered, CardSchedule, FINAL_WINDOW_MS},
    study_dto::*,
};
use crate::portability_dto::{LearningRecallCardFormat, LearningRecallContentDto};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use serde::Deserialize;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

#[derive(Clone)]
pub struct StudyRepository {
    db: Database,
}

fn json(error: serde_json::Error) -> AppError {
    AppError::InvalidState(format!("Invalid stored study data: {error}"))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredSources {
    One(StudySourceDto),
    Many(Vec<StudySourceDto>),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredVerification {
    enabled: bool,
    #[serde(default)]
    supported_claim_notes: Vec<String>,
}

/// The parts of a chat answer's stored source list a claim card cites.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSource {
    document_id: String,
    chunk_id: String,
    content: String,
    file_name: String,
    file_path: String,
    #[serde(default)]
    excerpt: Option<String>,
    #[serde(default)]
    chunk_excerpts: Option<Vec<StoredChunkExcerpt>>,
    #[serde(default)]
    citation_id: Option<u32>,
}

#[derive(Deserialize)]
struct StoredChunkExcerpt {
    excerpt: String,
}

#[derive(Default, Deserialize)]
struct StoredMessageMetadata {
    #[serde(default)]
    sources: Vec<StoredSource>,
    #[serde(default)]
    verification: StoredVerification,
}

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_lowercase()
}

fn strip_numeric_citations(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut output = String::with_capacity(value.len());
    let mut index = 0;
    while index < chars.len() {
        if chars.get(index) == Some(&'[') {
            let mut end = index + 1;
            while chars.get(end).is_some_and(|ch| ch.is_ascii_digit()) {
                end += 1;
            }
            if end > index + 1 && chars.get(end) == Some(&']') {
                index = end + 1;
                continue;
            }
        }
        if let Some(ch) = chars.get(index) {
            output.push(*ch);
        }
        index += 1;
    }
    output
}

fn citation_numbers(value: &str) -> Vec<u32> {
    let chars: Vec<char> = value.chars().collect();
    let mut result = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars.get(index) != Some(&'[') {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        let mut digits = String::new();
        while let Some(ch) = chars.get(end).filter(|ch| ch.is_ascii_digit()) {
            digits.push(*ch);
            end += 1;
        }
        if chars.get(end) == Some(&']') {
            if let Ok(number) = digits.parse::<u32>() {
                if !result.contains(&number) {
                    result.push(number);
                }
            }
            index = end + 1;
        } else {
            index += 1;
        }
    }
    result
}

fn matching_sentence<'a>(content: &'a str, claim: &str) -> Option<&'a str> {
    let target = normalized(claim);
    content
        .split_inclusive(['.', '!', '?', '\n'])
        .find(|sentence| {
            let candidate = normalized(&strip_numeric_citations(sentence));
            !candidate.is_empty()
                && (candidate == target
                    || candidate.contains(&target)
                    || target.contains(&candidate))
        })
}

fn terms(value: &str) -> std::collections::HashSet<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|term| {
            term.len() >= 3
                && ![
                    "the", "and", "for", "with", "that", "this", "from", "into", "were", "was",
                    "are", "has", "have",
                ]
                .contains(&term.as_str())
        })
        .collect()
}

fn best_source_index(claim: &str, sources: &[StoredSource]) -> Option<usize> {
    let claim_terms = terms(claim);
    sources
        .iter()
        .enumerate()
        .max_by_key(|(_, source)| {
            let body = source.excerpt.as_deref().unwrap_or(&source.content);
            claim_terms.intersection(&terms(body)).count()
        })
        .map(|(index, _)| index)
}

fn study_source(source: &StoredSource) -> StudySourceDto {
    let excerpt = source
        .excerpt
        .as_deref()
        .or_else(|| {
            source
                .chunk_excerpts
                .as_ref()
                .and_then(|items| items.first())
                .map(|item| item.excerpt.as_str())
        })
        .unwrap_or(&source.content);
    let mut dto = StudySourceDto::cited(
        source.chunk_id.clone(),
        source.document_id.clone(),
        source.file_name.clone(),
        source.file_path.clone(),
        excerpt.to_owned(),
        None,
        None,
    );
    dto.citation_id = source.citation_id.unwrap_or(0);
    dto
}

fn parse_recall_format(raw: &str) -> Result<LearningRecallCardFormat> {
    match raw {
        "multiple_choice" => Ok(LearningRecallCardFormat::MultipleChoice),
        "question_answer" => Ok(LearningRecallCardFormat::QuestionAnswer),
        "cloze" => Ok(LearningRecallCardFormat::Cloze),
        "reverse" => Ok(LearningRecallCardFormat::Reverse),
        "code_prediction" => Ok(LearningRecallCardFormat::CodePrediction),
        "reconstruction" => Ok(LearningRecallCardFormat::Reconstruction),
        other => Err(AppError::InvalidState(format!(
            "Invalid recall card format: {other}"
        ))),
    }
}

fn card(row: &SqliteRow) -> Result<StudyCardDto> {
    let stored: StoredSources = serde_json::from_str(row.get("source_json")).map_err(json)?;
    let citations = match stored {
        StoredSources::One(source) => vec![source],
        StoredSources::Many(sources) => sources,
    };
    let source = citations
        .first()
        .cloned()
        .ok_or_else(|| AppError::InvalidState("A study card has no source citation".into()))?;
    let recall_format = row
        .try_get::<Option<String>, _>("recall_format")
        .ok()
        .flatten()
        .map(|raw| parse_recall_format(&raw))
        .transpose()?;
    Ok(StudyCardDto {
        id: row.get("id"),
        format: StudyCardFormat::parse(row.get("format"))?,
        recall_format,
        deck_id: row.get("deck_id"),
        question: row.get("question"),
        answer: row.get("answer"),
        options: serde_json::from_str(row.get("options_json")).map_err(json)?,
        correct_index: row.get::<i64, _>("correct_index") as usize,
        explanation: row.get("explanation"),
        source,
        citations,
        topic: row.get("topic"),
        due_at: row.get("due_at"),
        interval_days: row.get("interval_days"),
        review_count: row.get("review_count"),
        lapses: row.get("lapses"),
        suspended: row.get::<i64, _>("suspended") != 0,
    })
}

async fn fetch_card(conn: &mut SqliteConnection, card_id: &str) -> Result<StudyCardDto> {
    let row = sqlx::query(
        "SELECT c.*, p.format AS recall_format \
         FROM study_cards c \
         LEFT JOIN learning_recall_card_profiles p ON p.card_id=c.id \
         WHERE c.id=?",
    )
    .bind(card_id)
    .fetch_one(conn)
    .await?;
    card(&row)
}

fn rating_name(rating: StudyRating) -> &'static str {
    match rating {
        StudyRating::Again => "again",
        StudyRating::Hard => "hard",
        StudyRating::Good => "good",
        StudyRating::Easy => "easy",
    }
}

fn schedule(row: &SqliteRow) -> CardSchedule {
    CardSchedule {
        stability: row.get("stability"),
        difficulty: row.get("difficulty"),
        last_reviewed_at: row.get("last_reviewed_at"),
        due_at: row.get("due_at"),
        interval_days: row.get("interval_days"),
        review_count: row.get("review_count"),
        lapses: row.get("lapses"),
    }
}

/// One answer to one card. A quiz answer has already been turned into its
/// rating: right is Good, wrong is Again.
pub(crate) struct CardReview<'a> {
    pub review_id: &'a str,
    pub card_id: &'a str,
    pub rating: StudyRating,
    pub correct: Option<bool>,
    pub selected_option: Option<usize>,
    pub expected_reviews: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewOutcome {
    Recorded,
    /// The same review ID was already recorded with the same answer.
    Replayed,
    /// The card was reviewed since the caller loaded it.
    Stale,
}

/// Record a review and move the card's FSRS schedule, inside the caller's
/// transaction. Every review of every card goes through here. A review ID
/// already recorded with a different answer is refused.
pub(crate) async fn record_review(
    tx: &mut WriteTx,
    review: &CardReview<'_>,
    now: i64,
) -> Result<ReviewOutcome> {
    let mode = if review.correct.is_some() {
        "quiz"
    } else {
        "flashcard"
    };
    let selected_option = review.selected_option.map(|index| index as i64);
    let existing = sqlx::query(
        "SELECT card_id,rating,mode,correct,selected_option FROM study_reviews WHERE id=?",
    )
    .bind(review.review_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(existing) = existing {
        let matches = existing.get::<String, _>("card_id") == review.card_id
            && existing.get::<String, _>("rating") == rating_name(review.rating)
            && existing.get::<String, _>("mode") == mode
            && existing.get::<Option<i64>, _>("correct") == review.correct.map(i64::from)
            && existing.get::<Option<i64>, _>("selected_option") == selected_option;
        if !matches {
            return Err(AppError::InvalidInput(
                "Review ID was already used with different review data.".into(),
            ));
        }
        return Ok(ReviewOutcome::Replayed);
    }
    let row = sqlx::query("SELECT c.stability,c.difficulty,c.last_reviewed_at,c.due_at,c.interval_days,c.review_count,c.lapses,c.suspended,t.target_at FROM study_cards c LEFT JOIN study_deck_targets t ON t.deck_id=c.deck_id WHERE c.id=?")
        .bind(review.card_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Study card no longer exists".into()))?;
    if row.get::<i64, _>("suspended") != 0 {
        return Err(AppError::InvalidState(
            "Resume this card before reviewing it.".into(),
        ));
    }
    let current = schedule(&row);
    if current.review_count != review.expected_reviews {
        return Ok(ReviewOutcome::Stale);
    }
    let next = current.review(review.rating, now, row.get("target_at"))?;
    sqlx::query("INSERT INTO study_reviews(id,card_id,reviewed_at,rating,mode,correct,selected_option) VALUES(?,?,?,?,?,?,?)")
        .bind(review.review_id)
        .bind(review.card_id)
        .bind(now)
        .bind(rating_name(review.rating))
        .bind(mode)
        .bind(review.correct)
        .bind(selected_option)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE study_cards SET stability=?,difficulty=?,last_reviewed_at=?,due_at=?,interval_days=?,review_count=?,lapses=? WHERE id=?")
        .bind(next.stability)
        .bind(next.difficulty)
        .bind(next.last_reviewed_at)
        .bind(next.due_at)
        .bind(next.interval_days)
        .bind(next.review_count)
        .bind(next.lapses)
        .bind(review.card_id)
        .execute(&mut **tx)
        .await?;
    Ok(ReviewOutcome::Recorded)
}

/// Insert a card row. Its schedule starts as a new FSRS card due at `due_at`.
async fn insert_card(tx: &mut WriteTx, deck_id: &str, card: &StudyCardDto) -> Result<()> {
    match card.format {
        StudyCardFormat::MultipleChoice
            if card.options.is_empty() || card.correct_index >= card.options.len() =>
        {
            return Err(AppError::InvalidInput(
                "Multiple-choice cards need a valid answer option.".into(),
            ));
        }
        StudyCardFormat::QuestionAnswer if !card.options.is_empty() => {
            return Err(AppError::InvalidInput(
                "Question-answer cards do not have answer choices.".into(),
            ));
        }
        _ => {}
    }
    let citations = if card.citations.is_empty() {
        std::slice::from_ref(&card.source)
    } else {
        &card.citations
    };
    sqlx::query("INSERT INTO study_cards(id,deck_id,question,answer,options_json,correct_index,explanation,source_json,topic,due_at,format) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&card.id)
        .bind(deck_id)
        .bind(&card.question)
        .bind(&card.answer)
        .bind(serde_json::to_string(&card.options).map_err(json)?)
        .bind(card.correct_index as i64)
        .bind(&card.explanation)
        .bind(serde_json::to_string(citations).map_err(json)?)
        .bind(&card.topic)
        .bind(card.due_at)
        .bind(card.format.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Insert a deck and its cards in the caller's unit of work.
async fn save_deck_in(tx: &mut WriteTx, deck: &StudyDeckDto) -> Result<()> {
    sqlx::query(
        "INSERT INTO study_decks (id,title,focus,study_goal,model_name,created_at) VALUES (?,?,?,?,?,?)",
    )
    .bind(&deck.id)
    .bind(&deck.title)
    .bind(&deck.focus)
    .bind(&deck.study_goal)
    .bind(&deck.model_name)
    .bind(deck.created_at)
    .execute(&mut **tx)
    .await?;
    for card in &deck.cards {
        insert_card(tx, &deck.id, card).await?;
    }
    Ok(())
}

/// Read a deck and its cards through the caller's unit of work.
async fn deck_in(conn: &mut SqliteConnection, id: &str) -> Result<StudyDeckDto> {
    let row = sqlx::query("SELECT d.*,t.target_at FROM study_decks d LEFT JOIN study_deck_targets t ON t.deck_id=d.id WHERE d.id=?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| AppError::NotFound("Study deck no longer exists".into()))?;
    let rows = sqlx::query(
        "SELECT c.*, p.format AS recall_format \
         FROM study_cards c \
         LEFT JOIN learning_recall_card_profiles p ON p.card_id=c.id \
         WHERE c.deck_id=? ORDER BY c.rowid",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(StudyDeckDto {
        id: row.get("id"),
        title: row.get("title"),
        focus: row.get("focus"),
        study_goal: row.get("study_goal"),
        model_name: row.get("model_name"),
        created_at: row.get("created_at"),
        target_at: row.get("target_at"),
        cards: rows.iter().map(card).collect::<Result<_>>()?,
    })
}

/// Set or clear a deck's target in the caller's unit of work. Setting one
/// makes every card that would next come up after it due now, so each is
/// recalled at least once before the target. False, and nothing changed,
/// when the deck does not exist.
pub(crate) async fn set_target_in(
    tx: &mut WriteTx,
    deck_id: &str,
    target_at: Option<i64>,
    now: i64,
) -> Result<bool> {
    let exists = sqlx::query("SELECT 1 FROM study_decks WHERE id=?")
        .bind(deck_id)
        .fetch_optional(&mut **tx)
        .await?;
    if exists.is_none() {
        return Ok(false);
    }
    match target_at {
        Some(target) => {
            sqlx::query("INSERT INTO study_deck_targets(deck_id,target_at) VALUES(?,?) ON CONFLICT(deck_id) DO UPDATE SET target_at=excluded.target_at")
                .bind(deck_id)
                .bind(target)
                .execute(&mut **tx)
                .await?;
            sqlx::query("UPDATE study_cards SET due_at=? WHERE deck_id=? AND due_at>?")
                .bind(now)
                .bind(deck_id)
                .bind(target.saturating_sub(FINAL_WINDOW_MS))
                .execute(&mut **tx)
                .await?;
        }
        None => {
            sqlx::query("DELETE FROM study_deck_targets WHERE deck_id=?")
                .bind(deck_id)
                .execute(&mut **tx)
                .await?;
        }
    }
    Ok(true)
}

impl StudyRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Insert the canonical Study deck in a caller-owned transaction. Learning
    /// Studio uses this only when creating its one linked deck per program.
    pub async fn insert_learning_deck_in_transaction(
        tx: &mut WriteTx,
        id: &str,
        title: &str,
        focus: &str,
        study_goal: &str,
        model_name: &str,
        created_at: i64,
    ) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO study_decks(id,title,focus,study_goal,model_name,created_at) VALUES(?,?,?,?,?,?)")
            .bind(id).bind(title).bind(focus).bind(study_goal).bind(model_name).bind(created_at)
            .execute(&mut **tx).await?;
        Ok(())
    }

    /// Insert a Learning-origin card into its program's deck.
    pub async fn insert_learning_card_in_transaction(
        tx: &mut WriteTx,
        card: &StudyCardDto,
    ) -> Result<()> {
        insert_card(tx, &card.deck_id, card).await
    }

    pub(super) async fn conversation_claims(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<VerifiedConversationClaim>> {
        let mut read = self.db.begin_read().await?;
        let exists: i64 = sqlx::query_scalar("SELECT count(*) FROM conversations WHERE id=?")
            .bind(conversation_id)
            .fetch_one(&mut *read)
            .await?;
        if exists == 0 {
            return Err(AppError::NotFound("Conversation no longer exists".into()));
        }
        let rows = sqlx::query("SELECT content, metadata FROM conversation_messages WHERE conversation_id=? AND role='assistant' AND status='completed' AND metadata IS NOT NULL ORDER BY created_at, id")
            .bind(conversation_id).fetch_all(&mut *read).await?;
        read.commit().await?;
        let mut claims = Vec::new();
        let mut seen_claims = std::collections::HashSet::new();
        for row in rows {
            let content: String = row.get("content");
            let metadata_text: String = row.get("metadata");
            let metadata: StoredMessageMetadata = match serde_json::from_str(&metadata_text) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if !metadata.verification.enabled || metadata.sources.is_empty() {
                continue;
            }
            for claim in metadata.verification.supported_claim_notes {
                let claim = claim.trim();
                if claim.is_empty() || !seen_claims.insert(normalized(claim)) {
                    continue;
                }
                let sentence = matching_sentence(&content, claim);
                let mut indices = sentence
                    .map(citation_numbers)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|number| {
                        metadata
                            .sources
                            .iter()
                            .position(|source| source.citation_id == Some(number))
                            .or_else(|| {
                                usize::try_from(number.saturating_sub(1))
                                    .ok()
                                    .filter(|index| *index < metadata.sources.len())
                            })
                    })
                    .collect::<Vec<_>>();
                if indices.is_empty() {
                    if let Some(index) = best_source_index(claim, &metadata.sources) {
                        indices.push(index);
                    }
                }
                let mut seen_sources = std::collections::HashSet::new();
                let mut citations = indices
                    .into_iter()
                    .filter_map(|index| metadata.sources.get(index))
                    .filter(|source| seen_sources.insert(source.chunk_id.clone()))
                    .map(study_source)
                    .collect::<Vec<_>>();
                StudySourceDto::number_all(&mut citations);
                if !citations.is_empty() {
                    claims.push(VerifiedConversationClaim {
                        answer: claim.to_owned(),
                        citations,
                    });
                }
            }
        }
        if claims.is_empty() {
            return Err(AppError::InvalidInput(
                "This conversation has no verified claims with citations yet.".into(),
            ));
        }
        Ok(claims)
    }

    pub async fn save(&self, deck: &StudyDeckDto) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        save_deck_in(&mut tx, deck).await?;
        tx.commit().await.map_err(AppError::from)
    }

    /// The interview deck for `deck.id`: saved when it is new, with `target_at`
    /// set when one is given and the deck does not have it already, in one
    /// write so a failure leaves no deck without its target and two calls
    /// cannot both create it.
    pub async fn ensure_interview_deck(
        &self,
        deck: &StudyDeckDto,
        target_at: Option<i64>,
        now: i64,
    ) -> Result<StudyDeckDto> {
        let mut tx = self.db.begin_write().await?;
        let saved_target = match deck_in(&mut tx, &deck.id).await {
            Ok(saved) => saved.target_at,
            Err(AppError::NotFound(_)) => {
                save_deck_in(&mut tx, deck).await?;
                None
            }
            Err(error) => return Err(error),
        };
        // Setting a date makes every card scheduled into its final window due now.
        // The same date again must not undo the rest a review scheduled before
        // the interview, and no date keeps the one the deck has.
        if target_at.is_some()
            && target_at != saved_target
            && !set_target_in(&mut tx, &deck.id, target_at, now).await?
        {
            return Err(AppError::NotFound("Study deck no longer exists".into()));
        }
        let result = deck_in(&mut tx, &deck.id).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn list(&self, now: i64) -> Result<Vec<StudyDeckSummaryDto>> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query("SELECT d.*, (SELECT count(*) FROM study_cards c WHERE c.deck_id=d.id) card_count, (SELECT count(*) FROM study_cards c WHERE c.deck_id=d.id AND c.suspended=0 AND c.due_at<=?) due_count, (SELECT count(*) FROM study_cards c WHERE c.deck_id=d.id AND c.suspended=1) suspended_count, (SELECT count(*) FROM study_reviews r JOIN study_cards c ON r.card_id=c.id WHERE c.deck_id=d.id AND r.mode='quiz') quiz_attempts, (SELECT count(*) FROM study_reviews r JOIN study_cards c ON r.card_id=c.id WHERE c.deck_id=d.id AND r.mode='quiz' AND r.correct=1) quiz_correct, (SELECT t.target_at FROM study_deck_targets t WHERE t.deck_id=d.id) target_at FROM study_decks d ORDER BY d.created_at DESC, d.id")
            .bind(now).fetch_all(&mut *read).await?;
        read.commit().await?;
        Ok(rows
            .into_iter()
            .map(|r| StudyDeckSummaryDto {
                id: r.get("id"),
                title: r.get("title"),
                focus: r.get("focus"),
                study_goal: r.get("study_goal"),
                created_at: r.get("created_at"),
                card_count: r.get("card_count"),
                due_count: r.get("due_count"),
                suspended_count: r.get("suspended_count"),
                quiz_attempts: r.get("quiz_attempts"),
                quiz_correct: r.get("quiz_correct"),
                target_at: r.get("target_at"),
            })
            .collect())
    }

    pub async fn get(&self, id: &str) -> Result<StudyDeckDto> {
        let mut read = self.db.begin_read().await?;
        let deck = deck_in(&mut read, id).await?;
        read.commit().await?;
        Ok(deck)
    }

    /// Set or clear the moment a deck must be remembered by. Setting one
    /// makes every card that would next come up after it due now, so each is
    /// recalled at least once before the target.
    pub async fn set_target(&self, deck_id: &str, target_at: Option<i64>, now: i64) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        if !set_target_in(&mut tx, deck_id, target_at, now).await? {
            return Err(AppError::NotFound("Study deck no longer exists".into()));
        }
        tx.commit().await.map_err(AppError::from)
    }

    pub async fn review(
        &self,
        request: &ReviewStudyCardRequestDto,
        now: i64,
    ) -> Result<StudyCardDto> {
        let mut tx = self.db.begin_write().await?;
        let row = sqlx::query("SELECT * FROM study_cards WHERE id=?")
            .bind(&request.card_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("Study card no longer exists".into()))?;
        let current = card(&row)?;
        if current.format == StudyCardFormat::QuestionAnswer && request.selected_option.is_some() {
            return Err(AppError::InvalidInput(
                "Question-answer recall cards do not accept quiz choices.".into(),
            ));
        }
        if request
            .selected_option
            .is_some_and(|index| index >= current.options.len())
        {
            return Err(AppError::InvalidInput(
                "Choose one of this question's answers".into(),
            ));
        }
        let (correct, rating) = answered(
            request.selected_option,
            current.correct_index,
            request.rating,
        );
        let outcome = record_review(
            &mut tx,
            &CardReview {
                review_id: &request.review_id,
                card_id: &current.id,
                rating,
                correct,
                selected_option: request.selected_option,
                expected_reviews: request.expected_reviews,
            },
            now,
        )
        .await?;
        if outcome == ReviewOutcome::Stale {
            return Err(AppError::InvalidState(
                "This card was already reviewed. Reopen the deck to refresh it.".into(),
            ));
        }
        let result = fetch_card(&mut tx, &current.id).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub async fn delete_deck(&self, id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM study_decks WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Add one card to an existing deck.
    pub async fn add_card(&self, card_dto: &StudyCardDto) -> Result<StudyCardDto> {
        let mut tx = self.db.begin_write().await?;
        let deck_exists = sqlx::query("SELECT 1 FROM study_decks WHERE id=?")
            .bind(&card_dto.deck_id)
            .fetch_optional(&mut *tx)
            .await?;
        if deck_exists.is_none() {
            return Err(AppError::NotFound("Study deck no longer exists".into()));
        }
        insert_card(&mut tx, &card_dto.deck_id, card_dto).await?;
        let saved = fetch_card(&mut tx, &card_dto.id).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Delete one card from its deck. Cascading foreign keys and triggers remove
    /// its reviews, recall profile/versions, duplicate suggestions, and content edits.
    pub async fn delete_card(&self, card_id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let result = sqlx::query("DELETE FROM study_cards WHERE id=?")
            .bind(card_id)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound("Study card no longer exists".into()));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Switch an existing card between question-answer and multiple-choice formats
    /// through the single-writer card text path, preserving schedule and citations.
    /// Refuses typed course-recall cards (cloze, reverse, code prediction,
    /// reconstruction) so their format-specific fields cannot be silently dropped.
    pub async fn set_card_format(
        &self,
        card_id: &str,
        format: StudyCardFormat,
        answer: &str,
        options: &[String],
        correct_index: usize,
        now: i64,
    ) -> Result<StudyCardDto> {
        let mut tx = self.db.begin_write().await?;
        let current = card_text::card_row(&mut tx.reading(), card_id)
            .await?
            .ok_or_else(|| AppError::NotFound("Study card no longer exists".into()))?;
        if let Some(profile) = &current.profile {
            if !matches!(
                profile.format,
                LearningRecallCardFormat::QuestionAnswer | LearningRecallCardFormat::MultipleChoice
            ) {
                return Err(AppError::InvalidInput(
                    "Change this typed card's format in its course Recall view so its format-specific fields aren't lost."
                        .into(),
                ));
            }
        }
        let recall_format = match format {
            StudyCardFormat::MultipleChoice => LearningRecallCardFormat::MultipleChoice,
            StudyCardFormat::QuestionAnswer => LearningRecallCardFormat::QuestionAnswer,
        };
        let recall_content = LearningRecallContentDto {
            prompt: current.question.clone(),
            answer: answer.to_owned(),
            explanation: current.explanation.clone(),
            options: options.to_vec(),
            correct_option_index: (format == StudyCardFormat::MultipleChoice)
                .then_some(correct_index),
            language: None,
            cloze_deletions: Vec::new(),
        };
        validate_content(recall_format, &recall_content)?;
        let profile_format = current.profile.as_ref().map(|_| recall_format);
        card_text::write_card_format(&mut tx, card_id, format, profile_format).await?;
        let profile_update = current
            .profile
            .as_ref()
            .map(|_| (&recall_content, card_text::FORMAT_CHANGED));
        card_text::write_card_text(
            &mut tx,
            card_id,
            &card_text::CardText {
                question: &current.question,
                answer,
                options,
                correct_index,
                explanation: &current.explanation,
                topic: None,
                profile: profile_update,
            },
            now,
        )
        .await?;
        let saved = fetch_card(&mut tx, card_id).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Pause or resume a card without changing its FSRS schedule.
    pub async fn set_card_suspended(&self, card_id: &str, suspended: bool) -> Result<StudyCardDto> {
        let mut tx = self.db.begin_write().await?;
        let result = sqlx::query("UPDATE study_cards SET suspended=? WHERE id=?")
            .bind(i64::from(suspended))
            .bind(card_id)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound("Study card no longer exists".into()));
        }
        let saved = fetch_card(&mut tx, card_id).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Clear a card's review history and reset its FSRS schedule to due at `now`.
    pub async fn reset_card_progress(&self, card_id: &str, now: i64) -> Result<StudyCardDto> {
        let mut tx = self.db.begin_write().await?;
        let exists = sqlx::query("SELECT 1 FROM study_cards WHERE id=?")
            .bind(card_id)
            .fetch_optional(&mut *tx)
            .await?;
        if exists.is_none() {
            return Err(AppError::NotFound("Study card no longer exists".into()));
        }
        let reset = CardSchedule::reset(now);
        sqlx::query("DELETE FROM study_reviews WHERE card_id=?")
            .bind(card_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE study_cards \
             SET stability=?, difficulty=?, last_reviewed_at=?, due_at=?, interval_days=?, review_count=?, lapses=? \
             WHERE id=?",
        )
        .bind(reset.stability)
        .bind(reset.difficulty)
        .bind(reset.last_reviewed_at)
        .bind(reset.due_at)
        .bind(reset.interval_days)
        .bind(reset.review_count)
        .bind(reset.lapses)
        .bind(card_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE learning_recall_card_profiles SET updated_at=? WHERE card_id=?")
            .bind(now)
            .bind(card_id)
            .execute(&mut *tx)
            .await?;
        let saved = fetch_card(&mut tx, card_id).await?;
        tx.commit().await?;
        Ok(saved)
    }
}

/// Editable metadata fields of a `study_decks` row, loaded for `study.deck` edits.
pub(crate) struct DeckMetadata {
    pub title: String,
    pub focus: String,
    pub study_goal: String,
}

pub(crate) async fn deck_metadata(
    conn: &mut SqliteConnection,
    deck_id: &str,
) -> Result<Option<DeckMetadata>> {
    let Some(row) = sqlx::query("SELECT title, focus, study_goal FROM study_decks WHERE id=?")
        .bind(deck_id)
        .fetch_optional(conn)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(DeckMetadata {
        title: row.get("title"),
        focus: row.get("focus"),
        study_goal: row.get("study_goal"),
    }))
}

/// The one function that updates a deck's editable metadata (`title`, `focus`, `study_goal`).
pub(crate) async fn write_deck_metadata(
    tx: &mut WriteTx,
    deck_id: &str,
    title: &str,
    focus: &str,
    study_goal: &str,
) -> Result<()> {
    let result = sqlx::query("UPDATE study_decks SET title=?, focus=?, study_goal=? WHERE id=?")
        .bind(title)
        .bind(focus)
        .bind(study_goal)
        .bind(deck_id)
        .execute(&mut **tx)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Study deck no longer exists".into()));
    }
    Ok(())
}
