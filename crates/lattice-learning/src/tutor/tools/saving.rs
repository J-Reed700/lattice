//! The tools that save what the learner learned: a recall card into the
//! course's deck, and a summary onto a lesson's note in the Notebook.

use super::{Access, CourseTool};
use crate::tutor::cards::NewCard;
use crate::tutor::course_turn::CourseTurn;
use crate::tutor::effects::CourseTurnEffect;
use crate::tutor::names::{Lesson, Source};
use async_trait::async_trait;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::application::services::tool_handles::SourceResult;
use lattice_core::shared::error::Result;
use serde_json::Value;

const QUESTION: &str = "question";
const ANSWER: &str = "answer";
const EXPLANATION: &str = "explanation";
const SOURCES: &str = "sources";
const SUMMARY: &str = "summary";
const LESSON: &str = "lesson";

/// `save_card`: a recall card for the course's deck, citing its sources.
pub(super) struct SaveCard;

#[async_trait]
impl CourseTool for SaveCard {
    fn name(&self) -> &'static str {
        "save_card"
    }

    fn access(&self) -> Access {
        Access::Writes(&[CourseTurnEffect::RecallCards, CourseTurnEffect::PracticeDue])
    }

    fn description(&self) -> &'static str {
        "Add a recall card to the course's deck, citing where it comes from. The card is due at \
         once and shows in the Recall tab."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new()
            .text(QUESTION, "The front of the card: the question to ask.")
            .text(ANSWER, "The back of the card: the answer.")
            .optional_text(EXPLANATION, "Why the answer holds. Optional.")
            .handles::<Source>(
                SOURCES,
                "The bracketed name of each source the card was taught from, such as [r2]. \
                 Required when the course has sources.",
            )
    }

    fn label(&self, _arguments: &Value) -> String {
        "Saved a recall card".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, _max_chars: usize) -> Result<Value> {
        let (question, answer, explanation, sources) =
            turn.read_arguments(&self.parameters(), arguments, |args| {
                Ok((
                    args.text(QUESTION)?,
                    args.text(ANSWER)?,
                    args.optional_text(EXPLANATION)?,
                    args.handles::<Source>(SOURCES)?,
                ))
            })?;
        let saved = turn
            .save_card(NewCard {
                question: &question,
                answer: &answer,
                explanation: explanation.as_deref().unwrap_or_default(),
                source_ids: sources.into_iter().map(|source| source.reference).collect(),
            })
            .await?;
        SourceResult::text(saved, None).into_data()
    }
}

/// `save_note`: the learner's summary, in their words, onto a lesson's note.
pub(super) struct SaveNote;

#[async_trait]
impl CourseTool for SaveNote {
    fn name(&self) -> &'static str {
        "save_note"
    }

    fn access(&self) -> Access {
        Access::Writes(&[CourseTurnEffect::Notebook])
    }

    fn description(&self) -> &'static str {
        "Save the learner's summary, in their words, to the course Notebook on a lesson's note."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new()
            .text(SUMMARY, "The learner's own words.")
            .optional_handle::<Lesson>(
                LESSON,
                "The lesson the outline names, by its bracketed name such as [l2]. Omit for the \
                 lesson this chat is on.",
            )
    }

    fn label(&self, _arguments: &Value) -> String {
        "Saved a note to the Notebook".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, _max_chars: usize) -> Result<Value> {
        let (summary, lesson) = turn.read_arguments(&self.parameters(), arguments, |args| {
            Ok((args.text(SUMMARY)?, args.optional_handle::<Lesson>(LESSON)?))
        })?;
        let saved = turn
            .save_note(
                lesson.as_ref().map(|lesson| lesson.reference.as_str()),
                &summary,
            )
            .await?;
        SourceResult::text(saved, None).into_data()
    }
}
