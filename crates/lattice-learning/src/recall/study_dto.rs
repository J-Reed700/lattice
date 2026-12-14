//! Study deck wire types, exported to TypeScript by the bindings generator.
use serde::{Deserialize, Serialize};

fn default_card_format() -> StudyCardFormat {
    StudyCardFormat::MultipleChoice
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StudyCardFormat {
    MultipleChoice,
    QuestionAnswer,
}

impl StudyCardFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MultipleChoice => "multiple_choice",
            Self::QuestionAnswer => "question_answer",
        }
    }

    pub fn parse(raw: &str) -> lattice_core::shared::error::Result<Self> {
        match raw {
            "multiple_choice" => Ok(Self::MultipleChoice),
            "question_answer" => Ok(Self::QuestionAnswer),
            other => Err(lattice_core::shared::error::AppError::InvalidState(
                format!("Invalid study card format: {other}"),
            )),
        }
    }
}

impl From<crate::portability_dto::LearningRecallCardFormat> for StudyCardFormat {
    fn from(format: crate::portability_dto::LearningRecallCardFormat) -> Self {
        use crate::portability_dto::LearningRecallCardFormat as F;
        match format {
            F::MultipleChoice => Self::MultipleChoice,
            F::QuestionAnswer | F::Cloze | F::Reverse | F::CodePrediction | F::Reconstruction => {
                Self::QuestionAnswer
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StudySourceDto {
    pub chunk_id: String,
    pub document_id: String,
    pub file_name: String,
    pub file_path: String,
    pub excerpt: String,
    /// External web source URL when this citation is not an indexed document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Backend-supplied 1-based citation number within the card's cited sources.
    pub citation_id: u32,
    pub support: lattice_core::application::contracts::replies::SupportDto,
}

impl StudySourceDto {
    /// Construct an unnumbered citation (`citation_id = 0`) whose `support`
    /// is derived via [`crate::dto::Cited::new`].
    pub fn cited(
        chunk_id: impl Into<String>,
        document_id: impl Into<String>,
        file_name: impl Into<String>,
        file_path: impl Into<String>,
        excerpt: impl Into<String>,
        url: Option<String>,
        full_text: Option<&str>,
    ) -> Self {
        let excerpt = excerpt.into();
        let cited = crate::dto::Cited::new(full_text, &excerpt);
        Self {
            chunk_id: chunk_id.into(),
            document_id: document_id.into(),
            file_name: file_name.into(),
            file_path: file_path.into(),
            excerpt,
            url,
            citation_id: cited.number,
            support: cited.support,
        }
    }

    /// Assign sequential 1-based `citation_id`s to sources whose `citation_id` is `0`.
    pub fn number_all(sources: &mut [Self]) {
        crate::dto::number_citations(
            sources,
            |source| Some(source.citation_id),
            |source, number| source.citation_id = number,
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StudyCardDto {
    pub id: String,
    #[serde(default = "default_card_format")]
    pub format: StudyCardFormat,
    /// When this card has a typed course-recall profile (e.g. cloze, reverse,
    /// code prediction, reconstruction), carries its rich recall format so deck
    /// views don't misclassify it as plain Q&A.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall_format: Option<crate::portability_dto::LearningRecallCardFormat>,
    pub deck_id: String,
    pub question: String,
    pub answer: String,
    pub options: Vec<String>,
    pub correct_index: usize,
    pub explanation: String,
    pub source: StudySourceDto,
    /// Every passage cited by the answer. `source` remains the primary passage
    /// for compatibility with decks created before multi-citation cards.
    #[serde(default)]
    pub citations: Vec<StudySourceDto>,
    pub topic: String,
    pub due_at: i64,
    pub interval_days: i64,
    pub review_count: i64,
    pub lapses: i64,
    #[serde(default)]
    pub suspended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StudyDeckDto {
    pub id: String,
    pub title: String,
    pub focus: String,
    #[serde(default)]
    pub study_goal: String,
    pub model_name: String,
    pub created_at: i64,
    /// When these cards must be remembered by, such as an interview. Reviews
    /// before then are spaced to land before it.
    #[serde(default)]
    pub target_at: Option<i64>,
    pub cards: Vec<StudyCardDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StudyDeckSummaryDto {
    pub id: String,
    pub title: String,
    pub focus: String,
    #[serde(default)]
    pub study_goal: String,
    pub created_at: i64,
    pub card_count: i64,
    pub due_count: i64,
    #[serde(default)]
    pub suspended_count: i64,
    pub quiz_attempts: i64,
    pub quiz_correct: i64,
    #[serde(default)]
    pub target_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GenerateStudyDeckRequestDto {
    pub title: String,
    pub document_ids: Vec<String>,
    pub focus: String,
    #[serde(default)]
    pub study_goal: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GenerateConversationStudyDeckRequestDto {
    pub conversation_id: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub(crate) struct VerifiedConversationClaim {
    pub answer: String,
    pub citations: Vec<StudySourceDto>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StudyRating {
    Again,
    Hard,
    Good,
    Easy,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStudyCardRequestDto {
    pub review_id: String,
    pub card_id: String,
    pub expected_reviews: i64,
    /// A selected option records a quiz answer; otherwise the rating records recall.
    pub selected_option: Option<usize>,
    pub rating: StudyRating,
}

/// Set or clear the moment a deck must be remembered by.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetStudyDeckTargetRequestDto {
    pub deck_id: String,
    pub target_at: Option<i64>,
}

/// Make a recall deck from a ready interview activity's questions and its
/// private answer guides.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateInterviewStudyDeckRequestDto {
    pub program_id: String,
    pub activity_id: String,
    pub target_at: Option<i64>,
}

/// Create a blank, learner-authored study deck without generating cards from documents.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateStudyDeckRequestDto {
    pub title: String,
    #[serde(default)]
    pub focus: String,
    #[serde(default)]
    pub study_goal: String,
}

/// Add a learner-authored card directly to an existing study deck.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddStudyCardRequestDto {
    pub deck_id: String,
    pub format: StudyCardFormat,
    pub question: String,
    pub answer: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub correct_index: usize,
    #[serde(default)]
    pub explanation: String,
    #[serde(default)]
    pub topic: String,
}

/// Convert an existing study card between question-answer and multiple-choice formats
/// while preserving its review schedule and citations.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetStudyCardFormatRequestDto {
    pub card_id: String,
    pub format: StudyCardFormat,
    pub answer: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub correct_index: usize,
}

/// Pause or resume a single study card without deleting it or losing its schedule.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetStudyCardSuspendedRequestDto {
    pub card_id: String,
    pub suspended: bool,
}
