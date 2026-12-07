//! Where a finding is: a part of the lesson, by the application's own indices,
//! and every way a reader names that part (a JSON pointer into the candidate,
//! an evidence ID, a quotation check's path, a flat unit index, a label).
use lattice_core::shared::text::plain_text;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The part of the material a finding is about: the application's own
/// zero-based `section-N` and question indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "unit", content = "index")]
pub enum FindingSite {
    Lesson,
    Section(usize),
    Question(usize),
}

impl FindingSite {
    /// The site of flat unit index `unit` in a lesson of `sections` sections: sections first, then questions.
    pub fn of_unit(unit: usize, sections: usize) -> Self {
        match unit.checked_sub(sections) {
            None => Self::Section(unit),
            Some(question) => Self::Question(question),
        }
    }

    /// [`Self::of_unit`] with the length of `candidate`'s `blocks` array (0 when it has none).
    pub fn in_candidate(candidate: &Value, unit: usize) -> Self {
        let sections = candidate
            .get("blocks")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        Self::of_unit(unit, sections)
    }

    /// The flat unit index of this site; none for the whole lesson.
    pub fn unit(self, sections: usize) -> Option<usize> {
        match self {
            Self::Lesson => None,
            Self::Section(index) => Some(index),
            Self::Question(index) => sections.checked_add(index),
        }
    }

    /// The site a JSON pointer into the candidate is in:
    /// `/blocks/3/title` is section 3, `/questions` the whole lesson.
    pub fn of_pointer(pointer: &str) -> Self {
        let mut parts = pointer.trim_start_matches('/').split('/');
        match (parts.next(), parts.next().and_then(index_segment)) {
            (Some("blocks"), Some(index)) => Self::Section(index),
            (Some("questions"), Some(index)) => Self::Question(index),
            _ => Self::Lesson,
        }
    }

    /// The site a candidate part names: an evidence ID (`blocks-3`,
    /// `questions-1`) or a quotation check's path (`blocks[3]`).
    pub fn of_part(id: &str) -> Option<Self> {
        let (field, index) = id
            .strip_suffix(']')
            .and_then(|id| id.split_once('['))
            .or_else(|| id.rsplit_once('-'))?;
        let index = index_segment(index)?;
        match field {
            "blocks" => Some(Self::Section(index)),
            "questions" => Some(Self::Question(index)),
            _ => None,
        }
    }

    /// ("blocks", 3) or ("questions", 1); none for the whole lesson.
    pub fn array(self) -> Option<(&'static str, usize)> {
        match self {
            Self::Lesson => None,
            Self::Section(index) => Some(("blocks", index)),
            Self::Question(index) => Some(("questions", index)),
        }
    }

    /// The pointer of the block or question this site is, or none for the
    /// whole lesson.
    pub fn pointer(self) -> Option<String> {
        self.array().map(|(list, index)| format!("/{list}/{index}"))
    }

    /// The pointer of `field` of this site's block or question.
    pub fn field_pointer(self, field: &str) -> Option<String> {
        self.pointer().map(|pointer| format!("{pointer}/{field}"))
    }

    /// `blocks-3`: how an evidence ID names this site.
    pub fn part_id(self) -> Option<String> {
        self.array().map(|(list, index)| format!("{list}-{index}"))
    }

    /// `blocks[3]`: how a quotation check's path names this site.
    pub fn path(self) -> Option<String> {
        self.array().map(|(list, index)| format!("{list}[{index}]"))
    }

    /// `lesson`, `section-3` or `question-1`: how a site is written in an id.
    pub fn id_text(self) -> String {
        match self {
            Self::Lesson => "lesson".to_owned(),
            Self::Section(index) => format!("section-{index}"),
            Self::Question(index) => format!("question-{index}"),
        }
    }

    /// "The whole lesson", "Section 4" or "Question 2".
    pub fn label(self) -> String {
        match self {
            Self::Lesson => "The whole lesson".to_owned(),
            Self::Section(index) => format!("Section {}", index + 1),
            Self::Question(index) => format!("Question {}", index + 1),
        }
    }

    /// "the lesson", "section 4" or "question 2".
    pub fn plain(self) -> String {
        match self {
            Self::Lesson => "the lesson".to_owned(),
            Self::Section(index) => format!("section {}", index + 1),
            Self::Question(index) => format!("question {}", index + 1),
        }
    }

    /// "Section 4 (candidate blocks-3)", or [`Self::label`] for the whole lesson.
    pub fn note_label(self) -> String {
        self.part_id().map_or_else(
            || self.label(),
            |id| format!("{} (candidate {id})", self.label()),
        )
    }

    /// "Section 2 · Defining Tool Schemas" (the title as plain text, trimmed);
    /// [`Self::label`] for a blank title and for other sites.
    pub fn titled(self, title: &str) -> String {
        let title = plain_text(title);
        let title = title.trim();
        match self {
            Self::Section(_) if !title.is_empty() => format!("{} \u{b7} {title}", self.label()),
            _ => self.label(),
        }
    }
}

/// An RFC 6901 array index: "0", or a nonzero digit followed by digits.
pub(crate) fn index_segment(segment: &str) -> Option<usize> {
    let digits = |rest: &str| rest.bytes().all(|byte| byte.is_ascii_digit());
    let canonical = segment == "0"
        || segment
            .strip_prefix(|c: char| ('1'..='9').contains(&c))
            .is_some_and(digits);
    canonical.then(|| segment.parse().ok()).flatten()
}
