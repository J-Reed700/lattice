//! Study validation and orchestration. Persisted state belongs to the repository.
use super::{study_dto::*, study_repository::StudyRepository};
use lattice_core::{
    application::ports::{LLMPort, LibraryPassagesPort},
    shared::{
        error::{AppError, Result},
        persistence::Database,
    },
};

fn not_blank(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AppError::InvalidInput(format!("{label} must not be empty")));
    }
    Ok(())
}

/// Normalized, validated answer fields shared by card creation and format switching.
pub(crate) struct NormalizedCardAnswer {
    pub answer: String,
    pub options: Vec<String>,
    pub correct_index: usize,
}

/// Validate and normalize the answer / multiple-choice options for a study card.
/// Multiple-choice questions require at least 2 distinct non-empty options and
/// a valid `correct_index` (no upper ceiling on option count).
pub(crate) fn validate_card_answer(
    format: StudyCardFormat,
    answer: &str,
    options: &[String],
    correct_index: usize,
) -> Result<NormalizedCardAnswer> {
    match format {
        StudyCardFormat::MultipleChoice => {
            let trimmed: Vec<String> = options
                .iter()
                .map(|option| option.trim().to_owned())
                .collect();
            if trimmed.len() < 2 || trimmed.iter().any(|option| option.is_empty()) {
                return Err(AppError::InvalidInput(
                    "Multiple-choice cards need at least 2 non-empty options.".into(),
                ));
            }
            let unique: std::collections::HashSet<String> =
                trimmed.iter().map(|option| option.to_lowercase()).collect();
            if unique.len() != trimmed.len() {
                return Err(AppError::InvalidInput(
                    "Multiple-choice options must be distinct.".into(),
                ));
            }
            let chosen = trimmed.get(correct_index).cloned().ok_or_else(|| {
                AppError::InvalidInput("Choose a valid right answer option.".into())
            })?;
            Ok(NormalizedCardAnswer {
                answer: chosen,
                options: trimmed,
                correct_index,
            })
        }
        StudyCardFormat::QuestionAnswer => {
            not_blank(answer, "Answer")?;
            Ok(NormalizedCardAnswer {
                answer: answer.trim().to_owned(),
                options: Vec::new(),
                correct_index: 0,
            })
        }
    }
}

pub fn validate_generation(request: &GenerateStudyDeckRequestDto) -> Result<()> {
    not_blank(&request.title, "Deck title")?;
    if request.document_ids.is_empty() {
        return Err(AppError::InvalidInput(
            "Select at least one document".into(),
        ));
    }
    if request.count == 0 {
        return Err(AppError::InvalidInput("Choose at least 1 card".into()));
    }
    // Upper card count is bounded dynamically by the active model's context
    // window via `study_generation::deck_output_tokens` and `ask::leaves_least_room`
    // rather than an arbitrary static cap.
    let mut seen = std::collections::HashSet::new();
    for id in &request.document_ids {
        uuid::Uuid::parse_str(id)
            .map_err(|_| AppError::InvalidInput("Invalid document ID".into()))?;
        if !seen.insert(id) {
            return Err(AppError::InvalidInput(
                "Select each document only once".into(),
            ));
        }
    }
    Ok(())
}

/// Passages for a deck, read from the library: every chunk of each selected
/// document that mentions a focus term, or with no focus every chunk in an
/// order that spreads any prefix evenly across the document. The deck
/// request takes as many as its window holds.
pub async fn passages(
    library: &dyn LibraryPassagesPort,
    ids: &[String],
    focus: &str,
) -> Result<Vec<StudySourceDto>> {
    const FOCUS_STOPWORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "have", "in",
        "into", "is", "it", "its", "of", "on", "or", "that", "the", "this", "to", "was", "were",
        "with", "about",
    ];
    let terms: Vec<_> = focus
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= 2 && !FOCUS_STOPWORDS.contains(&word.as_str()))
        .collect();
    let mut sources = Vec::new();
    for id in ids {
        let document = library
            .document_text(id)
            .await?
            .filter(|document| !document.chunks.is_empty())
            .ok_or_else(|| {
                AppError::InvalidInput(
                    "A selected document has no indexed text yet. Let its import finish first."
                        .into(),
                )
            })?;
        let order = if terms.is_empty() {
            spread(document.chunks.len())
        } else {
            (0..document.chunks.len()).collect()
        };
        for chunk in order
            .into_iter()
            .filter_map(|index| document.chunks.get(index))
        {
            if !terms.is_empty() {
                let text = chunk.text.to_lowercase();
                if !terms.iter().any(|term| text.contains(term.as_str())) {
                    continue;
                }
            }
            sources.push(StudySourceDto::cited(
                chunk.id.clone(),
                id.clone(),
                document.title.clone(),
                document.file_path.clone(),
                chunk.text.clone(),
                None,
                None,
            ));
        }
    }
    if sources.is_empty() {
        return Err(AppError::InvalidInput(
            "No passages matched that focus in the selected documents. Try a broader topic.".into(),
        ));
    }
    StudySourceDto::number_all(&mut sources);
    Ok(sources)
}

/// The indexes `0..len` in an order whose every prefix is spread evenly:
/// the middle first, then the middles of each half, and so on.
pub(super) fn spread(len: usize) -> Vec<usize> {
    let mut order = Vec::with_capacity(len);
    let mut ranges = std::collections::VecDeque::from([(0, len)]);
    while let Some((low, high)) = ranges.pop_front() {
        if low >= high {
            continue;
        }
        let middle = low + (high - low) / 2;
        order.push(middle);
        ranges.push_back((low, middle));
        ranges.push_back((middle + 1, high));
    }
    order
}

pub async fn generate_deck(
    repo: &StudyRepository,
    library: &dyn LibraryPassagesPort,
    llm: &dyn LLMPort,
    request: GenerateStudyDeckRequestDto,
) -> Result<StudyDeckDto> {
    validate_generation(&request)?;
    let sources = passages(library, &request.document_ids, &request.focus).await?;
    let now = chrono::Utc::now().timestamp_millis();
    let id = uuid::Uuid::new_v4().to_string();
    let cards = super::study_generation::generate(llm, &request, &sources, &id, now).await?;
    let deck = StudyDeckDto {
        id,
        title: request.title.trim().into(),
        focus: request.focus.trim().into(),
        study_goal: request.study_goal.trim().into(),
        model_name: llm.model_name().into(),
        created_at: now,
        target_at: None,
        cards,
    };
    repo.save(&deck).await?;
    Ok(deck)
}

pub async fn generate_conversation_deck(
    repo: &StudyRepository,
    llm: &dyn LLMPort,
    request: GenerateConversationStudyDeckRequestDto,
) -> Result<StudyDeckDto> {
    not_blank(&request.title, "Deck title")?;
    uuid::Uuid::parse_str(&request.conversation_id)
        .map_err(|_| AppError::InvalidInput("Invalid conversation ID".into()))?;
    let claims = repo.conversation_claims(&request.conversation_id).await?;
    let now = chrono::Utc::now().timestamp_millis();
    let id = uuid::Uuid::new_v4().to_string();
    let cards = super::study_generation::generate_from_conversation(llm, &claims, &id, now).await?;
    let deck = StudyDeckDto {
        id,
        title: request.title.trim().into(),
        focus: "Verified conversation claims".into(),
        study_goal: "Recall verified claims and their cited evidence".into(),
        model_name: llm.model_name().into(),
        created_at: now,
        target_at: None,
        cards,
    };
    repo.save(&deck).await?;
    Ok(deck)
}

pub async fn review(
    repo: &StudyRepository,
    request: ReviewStudyCardRequestDto,
) -> Result<StudyCardDto> {
    uuid::Uuid::parse_str(&request.review_id)
        .map_err(|_| AppError::InvalidInput("Invalid review ID".into()))?;
    repo.review(&request, chrono::Utc::now().timestamp_millis())
        .await
}

/// A target must be ahead of now and within a few years, so a mistyped date
/// cannot make every review land in the past or centuries out.
pub(crate) fn validate_target(target_at: Option<i64>, now: i64) -> Result<()> {
    const YEAR_MS: i64 = 366 * super::schedule::DAY_MS;
    match target_at {
        Some(target) if target <= now => Err(AppError::InvalidInput(
            "Choose a time that has not passed yet.".into(),
        )),
        Some(target) if target > now.saturating_add(5 * YEAR_MS) => Err(AppError::InvalidInput(
            "Choose a time within the next five years.".into(),
        )),
        _ => Ok(()),
    }
}

pub async fn set_target(
    repo: &StudyRepository,
    request: SetStudyDeckTargetRequestDto,
) -> Result<StudyDeckDto> {
    let now = chrono::Utc::now().timestamp_millis();
    validate_target(request.target_at, now)?;
    repo.set_target(&request.deck_id, request.target_at, now)
        .await?;
    repo.get(&request.deck_id).await
}

/// The IDs of the decks the course's ready interviews make.
pub(crate) async fn interview_deck_ids(
    database: &Database,
    program_id: &str,
) -> Result<Vec<String>> {
    super::interview_deck::deck_ids(database, program_id).await
}

/// A deck of the interview's questions, checked against its answer guides,
/// with the interview date as its target when one is given. Made again for
/// the same questions, it is the deck already made, reviews kept, with the
/// new date.
pub async fn create_interview_deck(
    repo: &StudyRepository,
    database: &Database,
    request: CreateInterviewStudyDeckRequestDto,
) -> Result<StudyDeckDto> {
    let now = chrono::Utc::now().timestamp_millis();
    validate_target(request.target_at, now)?;
    let material =
        super::interview_deck::load(database, &request.program_id, &request.activity_id).await?;
    let deck = super::interview_deck::deck(&material, now);
    repo.ensure_interview_deck(&deck, request.target_at, now)
        .await
}

/// Create an empty, learner-authored deck ready for manual cards.
pub async fn create_deck(
    repo: &StudyRepository,
    request: CreateStudyDeckRequestDto,
) -> Result<StudyDeckDto> {
    not_blank(&request.title, "Deck title")?;
    let now = chrono::Utc::now().timestamp_millis();
    let deck = StudyDeckDto {
        id: uuid::Uuid::new_v4().to_string(),
        title: request.title.trim().into(),
        focus: request.focus.trim().into(),
        study_goal: request.study_goal.trim().into(),
        model_name: "manual".into(),
        created_at: now,
        target_at: None,
        cards: Vec::new(),
    };
    repo.save(&deck).await?;
    Ok(deck)
}

/// Add a learner-authored card directly to an existing deck.
pub async fn add_card(
    repo: &StudyRepository,
    request: AddStudyCardRequestDto,
) -> Result<StudyCardDto> {
    not_blank(&request.deck_id, "Deck ID")?;
    not_blank(&request.question, "Question")?;
    let normalized = validate_card_answer(
        request.format,
        &request.answer,
        &request.options,
        request.correct_index,
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    let card_id = uuid::Uuid::new_v4().to_string();
    let mut source = StudySourceDto::cited(
        format!("manual-card:{card_id}"),
        String::new(),
        "Personal card",
        String::new(),
        "Learner-authored flashcard.",
        None,
        None,
    );
    StudySourceDto::number_all(std::slice::from_mut(&mut source));
    let citations = vec![source.clone()];
    let card = StudyCardDto {
        id: card_id,
        format: request.format,
        recall_format: None,
        deck_id: request.deck_id,
        question: request.question.trim().to_owned(),
        answer: normalized.answer,
        options: normalized.options,
        correct_index: normalized.correct_index,
        explanation: request.explanation.trim().to_owned(),
        source,
        citations,
        topic: request.topic.trim().to_owned(),
        due_at: now,
        interval_days: 0,
        review_count: 0,
        lapses: 0,
        suspended: false,
    };
    repo.add_card(&card).await
}

/// Delete a single card from its deck.
pub async fn delete_card(repo: &StudyRepository, card_id: &str) -> Result<()> {
    not_blank(card_id, "Card ID")?;
    repo.delete_card(card_id).await
}

/// Switch a card between question-answer and multiple-choice formats.
pub async fn set_card_format(
    repo: &StudyRepository,
    request: SetStudyCardFormatRequestDto,
) -> Result<StudyCardDto> {
    not_blank(&request.card_id, "Card ID")?;
    let normalized = validate_card_answer(
        request.format,
        &request.answer,
        &request.options,
        request.correct_index,
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    repo.set_card_format(
        &request.card_id,
        request.format,
        &normalized.answer,
        &normalized.options,
        normalized.correct_index,
        now,
    )
    .await
}

/// Pause or resume a single card.
pub async fn set_card_suspended(
    repo: &StudyRepository,
    request: SetStudyCardSuspendedRequestDto,
) -> Result<StudyCardDto> {
    not_blank(&request.card_id, "Card ID")?;
    repo.set_card_suspended(&request.card_id, request.suspended)
        .await
}

/// Reset a card's review history and FSRS schedule back to due now.
pub async fn reset_card_progress(repo: &StudyRepository, card_id: &str) -> Result<StudyCardDto> {
    not_blank(card_id, "Card ID")?;
    repo.reset_card_progress(card_id, chrono::Utc::now().timestamp_millis())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use lattice_core::application::ports::{LibraryChunk, LibraryDocumentText, LibraryPassageHit};
    use std::collections::HashSet;

    struct StubLibrary(LibraryDocumentText);

    #[async_trait]
    impl LibraryPassagesPort for StubLibrary {
        fn model_identity(&self) -> String {
            "stub".into()
        }

        async fn document_text(&self, _document_id: &str) -> Result<Option<LibraryDocumentText>> {
            Ok(Some(self.0.clone()))
        }

        async fn search(
            &self,
            _query: &str,
            _document_ids: &HashSet<String>,
            _limit: usize,
        ) -> Result<Vec<LibraryPassageHit>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn validate_generation_allows_any_positive_count_and_rejects_zero() {
        let doc_id = uuid::Uuid::new_v4().to_string();
        let make = |count| GenerateStudyDeckRequestDto {
            title: "Deck".into(),
            document_ids: vec![doc_id.clone()],
            focus: String::new(),
            study_goal: String::new(),
            count,
        };
        assert!(validate_generation(&make(0)).is_err());
        assert!(validate_generation(&make(1)).is_ok());
        assert!(validate_generation(&make(12)).is_ok());
        assert!(validate_generation(&make(25)).is_ok());
    }

    #[tokio::test]
    async fn passages_lowercases_stopwords_and_keeps_short_domain_acronyms() -> Result<()> {
        let doc_id = uuid::Uuid::new_v4().to_string();
        let library = StubLibrary(LibraryDocumentText {
            title: "Systems".into(),
            file_path: "systems.md".into(),
            mime_type: "text/markdown".into(),
            chunks: vec![
                LibraryChunk {
                    id: "c1".into(),
                    text: "SQL joins combine rows across normalized tables.".into(),
                },
                LibraryChunk {
                    id: "c2".into(),
                    text: "Photosynthesis converts sunlight into chemical energy with water."
                        .into(),
                },
            ],
        });
        let matched = passages(&library, std::slice::from_ref(&doc_id), "WITH SQL").await?;
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].chunk_id, "c1");
        Ok(())
    }
}
