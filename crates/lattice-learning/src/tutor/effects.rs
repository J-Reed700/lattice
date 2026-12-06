//! The views of a course that a course turn's tools change, so that a client
//! reads them again when the turn ends.

use serde::Serialize;

/// A view of the course that a tutor turn can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CourseTurnEffect {
    /// The course's Notebook: a lesson's note takes the learner's summary.
    Notebook,
    /// The course's recall cards, and the study decks they are kept in: a card
    /// is added, or reviewed.
    RecallCards,
    /// What is due for practice now: a card is due at once, or is rescheduled.
    PracticeDue,
}
