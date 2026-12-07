//! # Tutor
//!
//! A chat that teaches from a course (`docs/design/2026-10-28-tutor.md`): a
//! conversation made bound to one course (`conversations.program_id`) and, when
//! opened from a lesson, to that lesson (`conversations.lesson_id`). A tangent
//! branched from a lesson passage is bound by its `learning_tangents` row
//! instead; `CourseRole` names the two.
//!
//! [`CourseTurn`] is the course as a turn source: what a turn reads beside the
//! library, the tools it adds, and the tutor's prompt section ([`prompt`]), the
//! only place the study methods are spelled out. [`CourseTurnEffect`] names the
//! views of the course that those tools change. Deleting a course leaves its
//! tutor chats as ordinary chats; the foreign keys do that.

mod binding;
mod cards;
mod course_turn;
mod effects;
mod facts;
mod names;
mod notes;
mod passages;
pub(crate) mod prompt;
mod reading;
mod repository;
mod stretch;
mod tools;

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod tests;

pub use binding::{create_tutor_chat, CreateTutorChatRequestDto};
pub use course_turn::CourseTurn;
pub use effects::CourseTurnEffect;
pub use tools::course_turn_effects;
