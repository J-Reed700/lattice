//! The deterministic rules a lesson can break, and how a finding of each is
//! corrected.
use serde::{Deserialize, Serialize};

/// A deterministic rule a lesson can break; one variant for each place that
/// checks one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    /// The material could not be read as a whole.
    Unreadable,
    /// A schema violation.
    Schema,
    /// A teaching block has no body.
    BlockBody,
    /// A practice block lacks its rubric criteria.
    PracticeRubric,
    /// A quotation matches no saved reference.
    Quotation,
    /// A section has no title.
    TitleMissing,
    /// Two sections share a title.
    TitleRepeated,
    /// A check does not hold its answer back.
    CheckHoldback,
    /// A section opens a code fence it never closes.
    FenceUnclosed,
    /// A question has no prompt.
    PromptMissing,
    /// Two questions ask the same thing.
    PromptRepeated,
    /// A question has no answer explanation.
    ExplanationMissing,
    /// A question lacks [`CHOICES_PER_QUESTION`](crate::assessment::assessment_engine::checks::CHOICES_PER_QUESTION) distinct answer choices.
    Choices,
    /// A question's right choice is much longer than the others.
    KeyLongest,
    /// A question's prompt contains its answer.
    AnswerInPrompt,
    /// A question's feedback names a choice by letter, number, or position.
    ChoiceByPosition,
    /// A question's rationales do not match its choices.
    RationaleCount,
    /// A wrong choice has no reason.
    RationaleMissing,
    /// A specific sentence cites no source.
    Uncited,
    /// A citation is written into the lesson's text.
    CitationLabel,
    /// A sentence names a source by its number.
    SourceNumber,
    /// A sentence the lesson already said.
    SentenceRepeated,
    /// A check on an idea no example has shown.
    UnshownCheck,
    /// A recap before the reflection.
    RecapFirst,
    /// The mix of section kinds.
    SectionMix,
    /// The count of questions of each kind.
    QuestionCount,
    /// The lesson has no explanation section.
    NoExplanation,
    /// A kind of question is missing.
    QuestionKinds,
    /// A sentence copies the source's wording.
    CopiedWording,
    /// A sentence states unverified company internals as fact instead of scenario framing.
    CompanyFraming,
}

/// How a finding can be corrected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    /// Edits to existing text of its part, or citations appended or taken back.
    Edits,
    /// The material written again whole.
    Whole,
}

impl Rule {
    /// `Edits` when a fix always exists that replaces text in the finding's
    /// own part, changes an existing number or boolean, or appends or takes
    /// back a citation; `Whole` when a fix may need a missing or empty field,
    /// a part added or removed, a reordering, or material that cannot be read.
    pub fn remedy(self) -> Remedy {
        match self {
            Self::Quotation
            | Self::TitleRepeated
            | Self::CheckHoldback
            | Self::FenceUnclosed
            | Self::PromptRepeated
            | Self::KeyLongest
            | Self::AnswerInPrompt
            | Self::ChoiceByPosition
            | Self::Uncited
            | Self::CitationLabel
            | Self::SourceNumber
            | Self::SentenceRepeated
            | Self::CopiedWording
            | Self::CompanyFraming => Remedy::Edits,
            Self::Unreadable
            | Self::Schema
            | Self::BlockBody
            | Self::PracticeRubric
            | Self::TitleMissing
            | Self::PromptMissing
            | Self::ExplanationMissing
            | Self::Choices
            | Self::RationaleCount
            | Self::RationaleMissing
            | Self::UnshownCheck
            | Self::RecapFirst
            | Self::SectionMix
            | Self::QuestionCount
            | Self::NoExplanation
            | Self::QuestionKinds => Remedy::Whole,
        }
    }
}
