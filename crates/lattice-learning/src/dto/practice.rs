//! Grounded Practice Workbench sessions, tutoring, grading and proposals.
use super::*;

// Grounded Practice Workbench. These DTOs intentionally preserve the exact
// lesson/source versions used by an attempt; results never resolve through the
// mutable active-source pointers after a session starts.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeMode {
    Explore,
    Practice,
    Demonstrate,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeSessionStatus {
    Active,
    Submitted,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeHintLevel {
    OrientingQuestion,
    ConceptOrSource,
    PartialStrategy,
    WorkedExplanation,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningTutorRequestKind {
    Hint,
    Question,
    Critique,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeEvidenceDimension {
    Recall,
    Explanation,
    Application,
    Transfer,
}

/// The words a model writes for what a rubric criterion judges are the words
/// it is saved with.
impl Vocabulary for LearningPracticeEvidenceDimension {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("recall", Self::Recall),
        ("explanation", Self::Explanation),
        ("application", Self::Application),
        ("transfer", Self::Transfer),
    ];
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeGradeStatus {
    Provisional,
    Uncertain,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeAssistanceKind {
    SourceOpened,
    TutorResponse,
    Hint,
    SolutionRevealed,
    ModeChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeProposalKind {
    Misconception,
    FollowUp,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeProposalStatus {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeCriterionDto {
    pub id: String,
    pub dimension: LearningPracticeEvidenceDimension,
    pub title: String,
    pub description: String,
    pub max_points: i64,
}

/// Canonical citation number and quote-support state computed via `same_text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cited {
    pub number: u32,
    pub support: lattice_core::application::contracts::replies::SupportDto,
}

impl Cited {
    /// Construct an unnumbered citation (`number = 0`) whose `support` is
    /// derived from `quote` against optional `full_text` using `same_text`.
    pub fn new(full_text: Option<&str>, quote: &str) -> Self {
        Self {
            number: 0,
            support: lattice_core::application::contracts::replies::SupportDto::verify_quote(
                full_text, quote,
            ),
        }
    }
}

/// Assign sequential 1-based citation numbers to citable entries whose current
/// number is `0`, avoiding collisions with already-assigned positive numbers.
/// Return `None` from `current_number` to skip entries without a citation.
pub fn number_citations<T>(
    items: &mut [T],
    mut current_number: impl FnMut(&T) -> Option<u32>,
    mut set_number: impl FnMut(&mut T, u32),
) {
    let mut used = std::collections::HashSet::new();
    for item in items.iter() {
        if let Some(number) = current_number(item) {
            if number > 0 {
                used.insert(number);
            }
        }
    }
    let mut next = 1u32;
    for item in items.iter_mut() {
        if matches!(current_number(item), Some(0)) {
            while used.contains(&next) {
                next += 1;
            }
            set_number(item, next);
            used.insert(next);
            next += 1;
        }
    }
}

/// Assign missing 1-based citation numbers via [`number_citations`] and
/// recompute `support` for every entry via `set_support`.
pub fn hydrate_citations<T>(
    items: &mut [T],
    current_number: impl FnMut(&T) -> Option<u32>,
    set_number: impl FnMut(&mut T, u32),
    mut set_support: impl FnMut(&mut T),
) {
    number_citations(items, current_number, set_number);
    for item in items.iter_mut() {
        set_support(item);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeCitationDto {
    pub source_id: String,
    pub version_id: String,
    pub quote: String,
    #[serde(default)]
    pub number: u32,
    #[serde(default)]
    pub support: lattice_core::application::contracts::replies::SupportDto,
}

impl LearningPracticeCitationDto {
    /// Construct an unnumbered citation (`number = 0`) with `support` derived
    /// via [`Cited::new`].
    pub(crate) fn new(
        source_id: impl Into<String>,
        version_id: impl Into<String>,
        quote: impl Into<String>,
    ) -> Self {
        let quote = quote.into();
        let cited = Cited::new(None, &quote);
        Self {
            source_id: source_id.into(),
            version_id: version_id.into(),
            quote,
            number: cited.number,
            support: cited.support,
        }
    }

    /// Assign sequential citation numbers when missing and recompute every
    /// quote's `support` against its current version text with `same_text`.
    pub(crate) fn hydrate_list(
        citations: &mut [Self],
        version_texts: &std::collections::HashMap<String, String>,
    ) {
        hydrate_citations(
            citations,
            |citation| Some(citation.number),
            |citation, number| citation.number = number,
            |citation| {
                citation.support = Cited::new(
                    version_texts.get(&citation.version_id).map(String::as_str),
                    &citation.quote,
                )
                .support;
            },
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeArtifactDto {
    pub revision: i64,
    pub text: String,
    pub sha256: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeSessionSummaryDto {
    pub id: String,
    pub lesson_id: String,
    pub lesson_title: String,
    pub status: LearningPracticeSessionStatus,
    pub mode: LearningPracticeMode,
    pub revision: i64,
    pub artifact_revision: i64,
    pub source_version_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub submitted_at: Option<i64>,
    pub grade_status: Option<LearningPracticeGradeStatus>,
    #[serde(default)]
    pub task_kind: LearningPracticeTaskKind,
    #[serde(default)]
    pub revises_session_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningPracticeTaskKind {
    #[default]
    Independent,
    Guided,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeWorkspaceDto {
    pub program_id: String,
    pub sessions: Vec<LearningPracticeSessionSummaryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeAssistanceEventDto {
    pub id: String,
    pub kind: LearningPracticeAssistanceKind,
    pub mode: LearningPracticeMode,
    pub artifact_revision: i64,
    pub details: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeTutorTurnDto {
    pub id: String,
    pub prompt: String,
    pub response: String,
    pub request_kind: LearningTutorRequestKind,
    pub hint_level: Option<LearningPracticeHintLevel>,
    pub citations: Vec<LearningPracticeCitationDto>,
    pub proposal_ids: Vec<String>,
    pub model_name: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeProposalDto {
    pub id: String,
    pub kind: LearningPracticeProposalKind,
    pub text: String,
    pub evidence_quote: Option<String>,
    pub tutor_turn_id: Option<String>,
    pub status: LearningPracticeProposalStatus,
    pub created_at: i64,
    pub decided_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeCriterionResultDto {
    pub criterion_id: String,
    pub dimension: LearningPracticeEvidenceDimension,
    pub score: Option<i64>,
    pub max_points: i64,
    pub observation: String,
    pub evidence_quote: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeEvidenceEventDto {
    pub dimension: LearningPracticeEvidenceDimension,
    pub observed: bool,
    pub observation: String,
    pub evidence_quote: Option<String>,
    pub assistance_kinds: Vec<LearningPracticeAssistanceKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeResultDto {
    pub grade_status: LearningPracticeGradeStatus,
    pub artifact_revision: i64,
    pub artifact_text: String,
    pub rubric: Vec<LearningPracticeCriterionDto>,
    pub criteria: Vec<LearningPracticeCriterionResultDto>,
    pub evidence: Vec<LearningPracticeEvidenceEventDto>,
    pub mode_at_submission: LearningPracticeMode,
    pub assistance: Vec<LearningPracticeAssistanceEventDto>,
    pub grader_model: String,
    pub submitted_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeSessionDto {
    pub summary: LearningPracticeSessionSummaryDto,
    pub task_prompt: String,
    pub lesson_objective: String,
    pub rubric: Vec<LearningPracticeCriterionDto>,
    pub artifact: LearningPracticeArtifactDto,
    pub assistance: Vec<LearningPracticeAssistanceEventDto>,
    pub tutor_turns: Vec<LearningPracticeTutorTurnDto>,
    pub proposals: Vec<LearningPracticeProposalDto>,
    pub revealed_solution: Option<String>,
    pub revealed_solution_citations: Vec<LearningPracticeCitationDto>,
    pub result: Option<LearningPracticeResultDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StartLearningPracticeSessionRequestDto {
    pub operation_id: String,
    pub session_id: String,
    pub program_id: String,
    pub lesson_id: String,
    pub expected_program_revision: i64,
    pub mode: LearningPracticeMode,
    #[serde(default)]
    pub task_kind: LearningPracticeTaskKind,
    #[serde(default)]
    pub revises_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveLearningPracticeArtifactRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangeLearningPracticeModeRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
    pub mode: LearningPracticeMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenLearningPracticeSourceRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
    pub source_id: String,
    pub version_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RequestLearningTutorResponseRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
    pub request_kind: LearningTutorRequestKind,
    pub prompt: String,
    pub hint_level: Option<LearningPracticeHintLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealLearningPracticeSolutionRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubmitLearningPracticeAttemptRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DecideLearningPracticeProposalRequestDto {
    pub operation_id: String,
    pub program_id: String,
    pub session_id: String,
    pub expected_revision: i64,
    pub proposal_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningPracticeProfileDto {
    pub program_id: String,
    pub details: String,
    pub language: Option<String>,
    pub interview_at: Option<i64>,
    pub company: Option<String>,
    pub role: Option<String>,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveLearningPracticeProfileRequestDto {
    pub program_id: String,
    pub details: String,
    pub language: Option<String>,
    pub interview_at: Option<i64>,
    pub company: Option<String>,
    pub role: Option<String>,
    /// The revision the learner last read; 0 for a profile never saved.
    pub expected_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GetLearningPracticeProfileRequestDto {
    pub program_id: String,
}

/// Whether a course has a kind of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum KindFit {
    Fits,
    DoesNotFit,
    Checking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PracticeKindFitDto {
    pub kind: String,
    pub fit: KindFit,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PracticeFitDto {
    pub kinds: Vec<PracticeKindFitDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PracticeFitRequestDto {
    pub program_id: String,
}
