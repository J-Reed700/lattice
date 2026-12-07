//! A review finding: what raised it (`origin`), the part it is at (`site`),
//! the deterministic rule it reports (`rule`), the candidate's text at that
//! part (`candidate`), and what the review loop keeps of findings between
//! passes. Across review passes a finding is identified by what raised it and
//! what it is about (`FindingId`), never by its wording, which the reviewer
//! rewrites every pass. Rows stored before finding ids are identified by kind
//! and place (`FindingKey`).
use lattice_core::shared::text::same_text;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod candidate;
mod origin;
mod rule;
mod site;

#[cfg(test)]
pub(crate) use candidate::part_quote;
pub(crate) use candidate::{
    leaves, new_sentences, part_at, sentences_in, sentences_of, site_sha256, unit,
};
pub(crate) use origin::subject_of;
pub use origin::{FindingId, Origin, OriginKind, PlanCheck, Shortcoming};
pub use rule::{Remedy, Rule};
pub(crate) use site::index_segment;
pub use site::FindingSite;

/// What raised a finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// The teaching review: a section's check or a reviewer's issue.
    Teaching,
    /// An independent solution disagreed with a question's answer key.
    AnswerKey,
    /// A deterministic rule: the schema, a section's body or rubric, or
    /// the lesson's shape.
    Structure,
    /// A source quotation that matches no saved reference.
    Quotation,
}

impl FindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Teaching => "teaching",
            Self::AnswerKey => "answer_key",
            Self::Structure => "structure",
            Self::Quotation => "quotation",
        }
    }

    pub fn from_column(value: &str) -> Option<Self> {
        [
            Self::Teaching,
            Self::AnswerKey,
            Self::Structure,
            Self::Quotation,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    /// What raised the finding and what it is about.
    pub origin: Origin,
    pub kind: FindingKind,
    /// `None` for a reviewer's issue until the evidence check places it;
    /// an issue it cannot place is about the whole lesson.
    pub site: Option<FindingSite>,
    /// What the repair is asked to correct. It is written for the model.
    pub note: String,
    /// What is wrong, in plain words, for the user. Empty when the producer
    /// wrote none.
    #[serde(default)]
    pub summary: String,
    /// The passage the reviewer chose, when it chose one.
    pub passage: Option<String>,
    /// The whole sentence a sentence-level quotation finding is about.
    #[serde(default)]
    pub sentence: Option<String>,
    /// The second part a finding about two parts is about.
    #[serde(default)]
    pub also: Option<FindingSite>,
}

impl ReviewFinding {
    fn raised(
        origin: Origin,
        kind: FindingKind,
        site: Option<FindingSite>,
        note: impl Into<String>,
    ) -> Self {
        Self {
            origin,
            kind,
            site,
            note: note.into(),
            summary: String::new(),
            passage: None,
            sentence: None,
            also: None,
        }
    }

    /// A broken rule about the whole of the part at `site`.
    pub fn rule(rule: Rule, kind: FindingKind, site: FindingSite, note: impl Into<String>) -> Self {
        Self::raised(
            Origin::Rule {
                rule,
                subject: None,
            },
            kind,
            Some(site),
            note,
        )
    }

    /// `rule`, about one sentence or citation: `text` is that text. A blank
    /// `text` gives no subject.
    pub fn rule_about(
        rule: Rule,
        kind: FindingKind,
        site: FindingSite,
        text: &str,
        note: impl Into<String>,
    ) -> Self {
        let subject = (!same_text::fold(text).is_empty()).then(|| subject_of(text));
        Self::raised(Origin::Rule { rule, subject }, kind, Some(site), note)
    }

    /// A finding of the check against the course plan.
    pub fn plan(
        check: PlanCheck,
        subject: impl Into<String>,
        site: FindingSite,
        note: impl Into<String>,
    ) -> Self {
        Self::raised(
            Origin::Plan {
                check,
                subject: subject.into(),
            },
            FindingKind::Teaching,
            Some(site),
            note,
        )
    }

    /// An independent solution of `question` disagreed with its key.
    pub fn answer_key(question: usize, note: impl Into<String>) -> Self {
        Self::raised(
            Origin::AnswerKey,
            FindingKind::AnswerKey,
            Some(FindingSite::Question(question)),
            note,
        )
    }

    /// The reviewer's finding `number`, a flaw. `site` is none until the
    /// evidence check places it.
    pub fn reviewer(number: u32, site: Option<FindingSite>, note: impl Into<String>) -> Self {
        Self::reviewer_of(number, Shortcoming::Flaw, site, note)
    }

    /// The reviewer's finding `number` of `shortcoming`.
    pub fn reviewer_of(
        number: u32,
        shortcoming: Shortcoming,
        site: Option<FindingSite>,
        note: impl Into<String>,
    ) -> Self {
        Self::raised(
            Origin::Reviewer {
                number,
                shortcoming,
            },
            FindingKind::Teaching,
            site,
            note,
        )
    }

    /// A finding of `kind` at `site`, raised as that kind is; a reviewer's is
    /// numbered by its site, so one site is one finding.
    #[cfg(test)]
    pub(crate) fn of_kind(kind: FindingKind, site: FindingSite, note: impl Into<String>) -> Self {
        match kind {
            FindingKind::Teaching => {
                let number = match site {
                    FindingSite::Lesson => 0,
                    FindingSite::Section(index) => 2 * index + 1,
                    FindingSite::Question(index) => 2 * index + 2,
                };
                Self::reviewer(u32::try_from(number).unwrap_or_default(), Some(site), note)
            }
            FindingKind::Quotation => Self::rule(Rule::Quotation, kind, site, note),
            FindingKind::Structure => Self::rule(Rule::Schema, kind, site, note),
            FindingKind::AnswerKey => Self::raised(Origin::AnswerKey, kind, Some(site), note),
        }
    }

    /// This finding with the whole `sentence` it is about; none when blank.
    pub fn with_sentence(mut self, sentence: &str) -> Self {
        self.sentence = (!sentence.trim().is_empty()).then(|| sentence.trim().to_owned());
        self
    }

    /// This finding also about the part at `site`; no change when that is the
    /// part it is already at.
    pub fn with_also(mut self, site: FindingSite) -> Self {
        self.also = (Some(site) != self.site).then_some(site);
        self
    }

    /// This finding with the plain-words `summary` the user is shown.
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    /// This finding with `passage` as the passage it is about; none when
    /// `passage` is blank.
    pub fn with_passage(mut self, passage: &str) -> Self {
        self.passage = (!passage.trim().is_empty()).then(|| passage.to_owned());
        self
    }

    /// How this finding can be corrected: a rule's own remedy, edits for any
    /// other origin.
    pub fn remedy(&self) -> Remedy {
        match &self.origin {
            Origin::Rule { rule, .. } => rule.remedy(),
            Origin::Plan { .. } | Origin::AnswerKey | Origin::Reviewer { .. } => Remedy::Edits,
        }
    }

    /// Whether a repair may change any part to mend this finding: it is about the whole material, or about something the lesson lacks.
    pub fn mends_anywhere(&self) -> bool {
        matches!(self.site, None | Some(FindingSite::Lesson))
            || matches!(
                self.origin,
                Origin::Plan {
                    check: PlanCheck::Planned,
                    ..
                }
            )
    }

    /// Whether the lesson lacks teaching, which its correction adds without changing any existing sentence.
    pub fn adds(&self) -> bool {
        self.origin.adds()
    }

    /// This finding's identity: the same across passes while the same defect
    /// is raised, whatever its note says.
    pub fn id(&self) -> FindingId {
        FindingId::of(&self.origin, self.site.unwrap_or(FindingSite::Lesson))
    }

    /// The identity of rows stored before finding ids.
    pub(crate) fn place(&self) -> FindingKey {
        FindingKey {
            kind: self.kind,
            site: self.site.unwrap_or(FindingSite::Lesson),
        }
    }
}

/// The identity rows stored before finding ids have: a finding's kind and
/// place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FindingKey {
    pub kind: FindingKind,
    pub site: FindingSite,
}

impl FindingKey {
    /// The stored identity: `teaching:section-3`, `answer_key:question-1`,
    /// `structure:lesson`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.site.id_text())
    }
}

/// What an earlier review left with the user, for text that has not changed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    /// Findings stored by their own id.
    pub ids: BTreeSet<FindingId>,
    /// Rows stored before finding ids: every finding of the kind at the place.
    pub places: BTreeSet<FindingKey>,
    /// The reviewer's findings among those, each with the digest of its
    /// part's text.
    pub reviewer: Vec<(ReviewFinding, String)>,
    /// One more than the highest number of any reviewer finding stored for
    /// the lesson, changed text or not; none is zero.
    pub next_number: u32,
}

/// A finding the repairs stopped on: it waits for the user.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SetAside {
    pub finding: ReviewFinding,
    /// Repairs it was sent to.
    pub repairs: u8,
}

/// The part of the candidate a site names, as the user is shown it.
pub(crate) struct Unit {
    pub title: String,
    /// Binds a "keep as written" to this text: once the part changes, the
    /// user's decision no longer covers it.
    pub sha256: String,
    /// What to show when the reviewer chose no passage.
    pub passage: Option<String>,
}

#[cfg(test)]
#[path = "review_findings_tests.rs"]
mod tests;
