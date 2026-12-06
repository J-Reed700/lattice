//! The concerns a lesson's reviewer reports, and the section kinds each applies to.
use crate::dto::LearningBlockKind;
use crate::lessons::generation::depth_layers;
use crate::review_findings::Shortcoming;
use lattice_core::application::services::model_contract::shape::Vocabulary;
use serde::{Deserialize, Serialize};

/// A defect a lesson's reviewer owns; every other check is left to other checks.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LessonConcern {
    WorkedExample,
    ExplanationDepth,
    Exercise,
    AnswerGivenAway,
    CheckAnswer,
    NearMiss,
    Promise,
    LaterLesson,
    Workload,
}

impl LessonConcern {
    /// Every concern, in the order the reviewer is told them.
    pub(crate) const ALL: [Self; 9] = [
        Self::WorkedExample,
        Self::ExplanationDepth,
        Self::Exercise,
        Self::AnswerGivenAway,
        Self::CheckAnswer,
        Self::NearMiss,
        Self::Promise,
        Self::LaterLesson,
        Self::Workload,
    ];

    /// The ids of `concerns`, comma-separated.
    pub(crate) fn list(concerns: impl IntoIterator<Item = Self>) -> String {
        concerns
            .into_iter()
            .map(Self::id)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The concern's serialized name.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::WorkedExample => "worked_example",
            Self::ExplanationDepth => "explanation_depth",
            Self::Exercise => "exercise",
            Self::AnswerGivenAway => "answer_given_away",
            Self::CheckAnswer => "check_answer",
            Self::NearMiss => "near_miss",
            Self::Promise => "promise",
            Self::LaterLesson => "later_lesson",
            Self::Workload => "workload",
        }
    }

    /// What correcting a defect of this concern asks of the lesson.
    pub(crate) fn shortcoming(self) -> Shortcoming {
        match self {
            Self::ExplanationDepth => Shortcoming::Gap,
            Self::WorkedExample
            | Self::Exercise
            | Self::AnswerGivenAway
            | Self::CheckAnswer
            | Self::NearMiss
            | Self::Promise
            | Self::LaterLesson
            | Self::Workload => Shortcoming::Flaw,
        }
    }

    /// Whether a section of `kind` can fail this concern.
    pub(crate) fn applies_to(self, kind: &LearningBlockKind) -> bool {
        use LearningBlockKind as Kind;
        match self {
            Self::WorkedExample => matches!(kind, Kind::WorkedExample),
            Self::ExplanationDepth => kind.takes_teaching(),
            Self::Exercise => kind.sets_practice(),
            Self::AnswerGivenAway => matches!(kind, Kind::Check | Kind::GuidedPractice),
            Self::CheckAnswer => matches!(kind, Kind::Check),
            Self::NearMiss => matches!(kind, Kind::Contrast),
            Self::Promise | Self::LaterLesson => true,
            Self::Workload => false,
        }
    }

    /// Whether a section whose kind is `kind` (none when unreadable) takes this concern.
    pub(crate) fn takes(self, kind: Option<&LearningBlockKind>) -> bool {
        match kind {
            Some(kind) => self.applies_to(kind),
            None => LearningBlockKind::ALL
                .iter()
                .all(|kind| self.applies_to(kind)),
        }
    }

    /// What the reviewer is asked about this concern.
    pub(crate) fn asks(self) -> &'static str {
        match self {
            Self::WorkedExample => "A worked example does not follow from its stated premises to its stated result: work it through yourself, inspecting its stated conditions, quantities, units, procedure, any code's imports and calls, step naming (never naming a step after a different mechanism than the one the example performs) and step cross-references.",
            Self::ExplanationDepth => concat!(
                "An explanation or worked example stays on the surface: it does not build its idea in ",
                depth_layers!(),
                ", or it skips a reasoning step a motivated learner would have to ask a tutor to fill in. Judge depth against courseDepth, estimatedMinutes and priorKnowledge; do not flag a section that already builds its idea that way."
            ),
            Self::Exercise => "An exercise cannot be done as written, or its rubric does not evaluate the work it asks for: solve it yourself.",
            Self::AnswerGivenAway => "A check gives its answer away above its 'Check your thinking' line, which reveals the answer below it by design, or guided practice leaks its answer.",
            Self::CheckAnswer => "A check's answer, or its reasoning below its 'Check your thinking' line, is wrong.",
            Self::NearMiss => "A contrast's near-miss does not actually differ from its case in the feature it names.",
            Self::Promise => crate::lessons::practice_capabilities!(concern),
            Self::LaterLesson => "The lesson says a later lesson teaches something that no later lesson in the course plan teaches. This rests on the course plan, not on a source.",
            Self::Workload => "A specific objective cannot be scoped to the stated session, with every preceding lesson taken as known; a topic title alone is not a workload defect.",
        }
    }
}

/// The concerns an issue, outside every section, may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IssueConcern(pub(super) LessonConcern);

impl Vocabulary for IssueConcern {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("promise", Self(LessonConcern::Promise)),
        ("later_lesson", Self(LessonConcern::LaterLesson)),
        ("workload", Self(LessonConcern::Workload)),
    ];
}

/// The concerns a section's defect may name: those some section kind takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CheckConcern(pub(super) LessonConcern);

impl Vocabulary for CheckConcern {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("worked_example", Self(LessonConcern::WorkedExample)),
        ("explanation_depth", Self(LessonConcern::ExplanationDepth)),
        ("exercise", Self(LessonConcern::Exercise)),
        ("answer_given_away", Self(LessonConcern::AnswerGivenAway)),
        ("check_answer", Self(LessonConcern::CheckAnswer)),
        ("near_miss", Self(LessonConcern::NearMiss)),
        ("promise", Self(LessonConcern::Promise)),
        ("later_lesson", Self(LessonConcern::LaterLesson)),
    ];
}
