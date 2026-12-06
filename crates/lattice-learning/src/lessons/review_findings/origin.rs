//! What raised a finding, and the id that names it across review passes. An
//! id is written from the finding's origin and site and read back to the
//! origin's kind here, so its text has one writer and one reader.
use super::{FindingSite, Rule};
use lattice_core::domain::learning::claim_review::text_sha256;
use lattice_core::shared::text::same_text;
use serde::de::value::{Error as NameError, StrDeserializer};
use serde::de::{DeserializeOwned, Error as _, IntoDeserializer};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::fmt;

/// What the check of a lesson against its course plan found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanCheck {
    Planned,
    Used,
    Contradiction,
    Unseen,
}

impl PlanCheck {
    /// Whether the check finds something the lesson lacks.
    pub fn lacks(self) -> bool {
        matches!(self, Self::Used | Self::Planned)
    }
}

/// What the teaching reviewer found wrong with a part.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Shortcoming {
    /// A defect in the part's own text: correcting it changes a sentence the part has.
    #[default]
    Flaw,
    /// Teaching the part lacks: correcting it adds teaching without changing an
    /// existing sentence, so taking the part out never settles it.
    Gap,
}

impl Shortcoming {
    /// Whether correcting the shortcoming adds teaching.
    pub fn adds(self) -> bool {
        self == Self::Gap
    }
}

/// What raised a finding, and what it is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "by")]
pub enum Origin {
    /// `subject` is the digest of the one sentence or citation the rule is
    /// about; none for a rule about the whole part.
    Rule { rule: Rule, subject: Option<String> },
    /// The check against the course plan.
    Plan { check: PlanCheck, subject: String },
    /// An independent solution disagreed with the question's key.
    AnswerKey,
    /// The teaching reviewer; `number` is the finding's own among the
    /// reviewer's findings on one lesson.
    Reviewer {
        number: u32,
        /// A finding stored without one was a flaw, which the default reads it as.
        #[serde(default)]
        shortcoming: Shortcoming,
    },
}

/// What raised a finding and which of its checks, without place or subject.
/// Its text is the first part of a finding's id: `Display` writes it and
/// `split` reads it back. Serialized, a kind is that text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OriginKind {
    Rule(Rule),
    Plan(PlanCheck),
    AnswerKey,
    Reviewer(Shortcoming),
}

impl OriginKind {
    const RULE: &'static str = "rule";
    const PLAN: &'static str = "plan";
    const ANSWER_KEY: &'static str = "key";
    const REVIEWER: &'static str = "reviewer";

    /// Whether the lesson lacks teaching, which the correction adds without
    /// changing any existing sentence, so taking the part out never settles
    /// the finding. The one rule behind [`Origin::adds`] and a finding id's.
    pub fn adds(self) -> bool {
        match self {
            Self::Plan(check) => check.lacks(),
            Self::Reviewer(shortcoming) => shortcoming.adds(),
            Self::Rule(_) | Self::AnswerKey => false,
        }
    }

    /// The kind `text` begins with, and what follows it. A reviewer's text
    /// names its shortcoming unless it is a flaw.
    fn split(text: &str) -> Option<(Self, &str)> {
        fn part(text: &str) -> (&str, &str) {
            text.split_once('/').unwrap_or((text, ""))
        }
        let (head, rest) = part(text);
        let (name, after) = part(rest);
        match head {
            Self::RULE => Some((Self::Rule(named(name)?), after)),
            Self::PLAN => Some((Self::Plan(named(name)?), after)),
            Self::ANSWER_KEY => Some((Self::AnswerKey, rest)),
            Self::REVIEWER => Some(
                match named::<Shortcoming>(name)
                    .filter(|shortcoming| *shortcoming != Shortcoming::Flaw)
                {
                    Some(shortcoming) => (Self::Reviewer(shortcoming), after),
                    None => (Self::Reviewer(Shortcoming::Flaw), rest),
                },
            ),
            _ => None,
        }
    }
}

impl fmt::Display for OriginKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule(rule) => {
                write!(f, "{}/", Self::RULE)?;
                write_name(f, rule)
            }
            Self::Plan(check) => {
                write!(f, "{}/", Self::PLAN)?;
                write_name(f, check)
            }
            Self::AnswerKey => f.write_str(Self::ANSWER_KEY),
            Self::Reviewer(Shortcoming::Flaw) => f.write_str(Self::REVIEWER),
            Self::Reviewer(shortcoming) => {
                write!(f, "{}/", Self::REVIEWER)?;
                write_name(f, shortcoming)
            }
        }
    }
}

impl Serialize for OriginKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for OriginKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        match Self::split(&text) {
            Some((kind, "")) => Ok(kind),
            _ => Err(D::Error::custom(format!(
                "{text:?} is not a kind of finding"
            ))),
        }
    }
}

impl Origin {
    /// What raised the finding and which of its checks.
    pub fn kind(&self) -> OriginKind {
        match self {
            Self::Rule { rule, .. } => OriginKind::Rule(*rule),
            Self::Plan { check, .. } => OriginKind::Plan(*check),
            Self::AnswerKey => OriginKind::AnswerKey,
            Self::Reviewer { shortcoming, .. } => OriginKind::Reviewer(*shortcoming),
        }
    }

    /// Whether the teaching reviewer raised the finding.
    pub fn is_reviewer(&self) -> bool {
        matches!(self, Self::Reviewer { .. })
    }

    /// The number of a reviewer's finding.
    pub fn reviewer_number(&self) -> Option<u32> {
        match self {
            Self::Reviewer { number, .. } => Some(*number),
            Self::Rule { .. } | Self::Plan { .. } | Self::AnswerKey => None,
        }
    }

    /// Whether the lesson lacks teaching: [`OriginKind::adds`].
    pub fn adds(&self) -> bool {
        self.kind().adds()
    }
}

/// A finding's identity across passes and reviews.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FindingId(String);

impl FindingId {
    /// The id of the finding `origin` raised at `site`: the same across passes
    /// while the same defect is raised, whatever its note says.
    pub(super) fn of(origin: &Origin, site: FindingSite) -> Self {
        let site = site.id_text();
        let kind = origin.kind();
        Self(match origin {
            Origin::Rule { subject: None, .. } => format!("{kind}/{site}"),
            Origin::Rule {
                subject: Some(subject),
                ..
            } => format!("{kind}/{site}/{subject}"),
            Origin::Plan {
                check: PlanCheck::Planned,
                subject,
            } => format!("{kind}/{subject}"),
            Origin::Plan { subject, .. } => format!("{kind}/{site}/{subject}"),
            Origin::AnswerKey => format!("{kind}/{site}"),
            Origin::Reviewer { number, .. } => format!("{kind}/{number}"),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A stored id read back.
    pub(crate) fn stored(id: String) -> Self {
        Self(id)
    }

    /// What raised the finding, read from the first part of its id; none for
    /// an id no finding has.
    pub(crate) fn kind(&self) -> Option<OriginKind> {
        OriginKind::split(&self.0).map(|(kind, _)| kind)
    }

    /// The shortcoming and number of a reviewer's finding's id; none for any
    /// other id.
    pub(crate) fn reviewer(&self) -> Option<(Shortcoming, u32)> {
        match OriginKind::split(&self.0)? {
            (OriginKind::Reviewer(shortcoming), number) => {
                Some((shortcoming, number.parse().ok()?))
            }
            _ => None,
        }
    }

    /// Whether the lesson lacks the teaching the finding names: `OriginKind::adds`.
    pub(crate) fn adds(&self) -> bool {
        self.kind().is_some_and(OriginKind::adds)
    }

    /// Whether taking the part at `site` out of the lesson settles the finding: it is about that part's own text, not the whole lesson or something the lesson lacks.
    pub(crate) fn ends_with_its_part(&self, site: FindingSite) -> bool {
        site != FindingSite::Lesson && !self.adds()
    }
}

/// Writes the name a fieldless enum has when serialized, which is how its
/// serde attributes spell it: a variant never gets a second spelling here.
fn write_name<T: Serialize>(f: &mut fmt::Formatter<'_>, value: &T) -> fmt::Result {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => f.write_str(&name),
        _ => Err(fmt::Error),
    }
}

/// The variant of a fieldless enum that `name` is the serialized name of.
fn named<T: DeserializeOwned>(name: &str) -> Option<T> {
    let name: StrDeserializer<'_, NameError> = name.into_deserializer();
    T::deserialize(name).ok()
}

/// The digest a sentence-level subject is named by: unique among one
/// lesson's sentences, and short enough for a model to copy.
pub(crate) fn subject_of(text: &str) -> String {
    text_sha256(&same_text::fold(text))
        .chars()
        .take(16)
        .collect()
}
