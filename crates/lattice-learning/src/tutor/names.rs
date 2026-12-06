//! What a tutor chat shows its model, under the names it gives each thing. A
//! tool takes a name back and the app resolves it; no id, no list position and
//! no offset is ever written by the model. The names are kept with the chat,
//! so a name a turn showed still means the same thing in a later turn.

use super::course_turn::CourseTurn;
use lattice_core::application::services::model_contract::shown::{Drawn, Kind};
use lattice_core::application::services::model_contract::tools::{
    ArgumentError, Arguments, Parameters,
};
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A lesson of the course the outline lists.
pub(super) struct Lesson(pub String);

impl Kind for Lesson {
    const PREFIX: &'static str = "l";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.0.clone()
    }
}

/// A source version of the course.
pub(super) struct Source(pub String);

impl Kind for Source {
    const PREFIX: &'static str = "r";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.0.clone()
    }
}

/// A card of the course's deck.
pub(super) struct Card(pub String);

impl Kind for Card {
    const PREFIX: &'static str = "c";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.0.clone()
    }
}

/// One option of a multiple-choice card: the card and the option's place in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Chosen {
    pub card: String,
    pub index: usize,
}

/// An option of a multiple-choice card.
pub(super) struct Choice(pub Chosen);

impl Kind for Choice {
    const PREFIX: &'static str = "o";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = Chosen;

    fn reference(&self) -> Chosen {
        self.0.clone()
    }
}

/// Where a section is: its lesson and the section's place in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SectionAt {
    pub lesson: String,
    pub index: u32,
}

/// A section of a lesson. Its prefix is not `s`: a chat's names also hold the
/// library tools' sources under that one.
pub(super) struct Section(pub SectionAt);

impl Kind for Section {
    const PREFIX: &'static str = "e";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = SectionAt;

    fn reference(&self) -> SectionAt {
        self.0.clone()
    }
}

impl CourseTurn {
    /// The bracketed name `thing` is shown under, given the first time it is shown.
    pub(super) fn name<K: Kind>(&self, thing: K) -> Result<String> {
        Ok(self.names.name(thing)?.bracketed())
    }

    /// The bracketed name section `index` of `lesson` is shown under.
    pub(super) fn section_name(&self, lesson: &str, index: u32) -> Result<String> {
        self.name(Section(SectionAt {
            lesson: lesson.to_string(),
            index,
        }))
    }

    /// A section's title with the bracketed name it is shown under.
    pub(super) fn named_section(&self, lesson: &str, index: u32, title: &str) -> Result<String> {
        Ok(format!("{title} {}", self.section_name(lesson, index)?))
    }

    /// The arguments of one call read against the chat's names; a name that
    /// resolves to nothing is tool-error text the model can act on.
    pub(super) fn read_arguments<T>(
        &self,
        parameters: &Parameters,
        arguments: &Value,
        read: impl FnOnce(&Arguments<'_>) -> std::result::Result<T, ArgumentError>,
    ) -> Result<T> {
        self.names
            .with(|scope| read(&parameters.read(arguments, scope)))
            .map_err(|error| AppError::InvalidInput(error.0))
    }

    /// Keeps the names given since they were last kept. Fails when they
    /// cannot be kept: a name the model was shown must mean the same thing in
    /// a later turn.
    pub(super) async fn keep_names(&self) -> Result<()> {
        self.names.save().await
    }
}
