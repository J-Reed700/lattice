//! The tools that run a review session: the cards that are due, asking one,
//! and rating the learner's answer into its schedule.

use super::{Access, CourseTool};
use crate::recall::study_dto::StudyRating;
use crate::tutor::course_turn::CourseTurn;
use crate::tutor::effects::CourseTurnEffect;
use crate::tutor::names::{Card, Choice};
use async_trait::async_trait;
use lattice_core::application::services::model_contract::shape::Vocabulary;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::application::services::tool_handles::SourceResult;
use lattice_core::shared::error::Result;
use serde_json::Value;

/// The parameter of the tools that take one card.
const CARD: &str = "card";

/// The parameters of `record_recall` that say how the answer went.
const RATING: &str = "rating";
const OPTION: &str = "option";

impl Vocabulary for StudyRating {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("again", StudyRating::Again),
        ("hard", StudyRating::Hard),
        ("good", StudyRating::Good),
        ("easy", StudyRating::Easy),
    ];
}

fn card_parameters() -> Parameters {
    Parameters::new().handle::<Card>(
        CARD,
        "The bracketed name of a card, such as [c1], from the turn's facts or due_reviews.",
    )
}

/// The note that closes the due cards when `left` of them did not fit.
fn unshown_note(left: usize) -> String {
    format!("[{left} more did not fit. Call due_reviews again after rating these.]")
}

/// `due_reviews`: the course's cards that are due, fronts only.
pub(super) struct DueReviews;

#[async_trait]
impl CourseTool for DueReviews {
    fn name(&self) -> &'static str {
        "due_reviews"
    }

    fn access(&self) -> Access {
        Access::Reads
    }

    fn description(&self) -> &'static str {
        "This course's recall cards that are due, mixed across its modules. Fronts only: ask the \
         learner with ask_card, then rate their answer with record_recall."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new()
    }

    fn label(&self, _arguments: &Value) -> String {
        "Checked the cards due".to_string()
    }

    async fn run(&self, turn: &CourseTurn, _arguments: &Value, max_chars: usize) -> Result<Value> {
        SourceResult::text(turn.due_reviews(max_chars).await?, None).into_data()
    }
}

impl CourseTurn {
    /// As many due cards as `max_chars` shows, saying how many are left. The
    /// rest are not read on: they come first once these are rated.
    async fn due_reviews(&self, max_chars: usize) -> Result<String> {
        let cards = self.due_cards().await?;
        if cards.is_empty() {
            return Ok("No cards are due.".to_string());
        }
        let total = cards.len();
        let mut out = format!("{total} due:\n");
        let mut out_chars = out.chars().count();
        let closing = unshown_note(total).chars().count();
        let mut shown = 0;
        for card in &cards {
            let entry = self.card_entry(&card.id, &card.front, &card.options)?;
            let entry_chars = entry.chars().count();
            if out_chars + entry_chars + closing > max_chars {
                break;
            }
            out.push_str(&entry);
            out_chars += entry_chars;
            shown += 1;
        }
        if shown < total {
            out.push_str(&unshown_note(total - shown));
        }
        Ok(out)
    }
}

/// `ask_card`: records that the tutor asks a due card, and gives it to put to
/// the learner.
pub(super) struct AskCard;

#[async_trait]
impl CourseTool for AskCard {
    fn name(&self) -> &'static str {
        "ask_card"
    }

    /// It writes only that the card was asked, which the tutor reads when it
    /// rates the answer and no view of the course shows.
    fn access(&self) -> Access {
        Access::Writes(&[])
    }

    fn description(&self) -> &'static str {
        "Ask the learner one of the course's due cards: records that you asked it and gives the \
         card to put to them as written. Rate their answer with record_recall afterwards."
    }

    fn parameters(&self) -> Parameters {
        card_parameters()
    }

    fn label(&self, _arguments: &Value) -> String {
        "Asked a recall card".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, _max_chars: usize) -> Result<Value> {
        let card = turn.read_arguments(&self.parameters(), arguments, |args| {
            args.handle::<Card>(CARD)
        })?;
        SourceResult::text(turn.ask_card(&card.reference).await?, None).into_data()
    }
}

/// `record_recall`: rates the learner's answer to a card into its schedule.
pub(super) struct RecordRecall;

#[async_trait]
impl CourseTool for RecordRecall {
    fn name(&self) -> &'static str {
        "record_recall"
    }

    fn access(&self) -> Access {
        Access::Writes(&[CourseTurnEffect::RecallCards, CourseTurnEffect::PracticeDue])
    }

    fn description(&self) -> &'static str {
        "Rate the learner's answer to a card into its review schedule, the same schedule the \
         Recall tab uses. Only for a card you asked with ask_card: the turn's facts and \
         due_reviews give its card name. The rating comes from the learner's answer: again if \
         they missed it, hard if they got it with difficulty, good if they recalled it, easy if \
         it was effortless. When the answer alone does not settle it, ask them how it went first."
    }

    fn parameters(&self) -> Parameters {
        card_parameters()
            .optional_choice::<StudyRating>(
                RATING,
                "How the learner's answer went. Not for a multiple-choice card: its option decides.",
            )
            .optional_handle::<Choice>(
                OPTION,
                "For a multiple-choice card: the bracketed name of the option the learner chose, such as [o3], which decides the rating.",
            )
    }

    fn label(&self, _arguments: &Value) -> String {
        "Rated a recall card".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, _max_chars: usize) -> Result<Value> {
        let (card, rating, option) =
            turn.read_arguments(&self.parameters(), arguments, |args| {
                Ok((
                    args.handle::<Card>(CARD)?,
                    args.optional_choice::<StudyRating>(RATING)?,
                    args.optional_handle::<Choice>(OPTION)?,
                ))
            })?;
        let recorded = turn
            .rate_card(
                &card.reference,
                rating,
                option.map(|option| option.reference),
            )
            .await?;
        SourceResult::text(recorded, None).into_data()
    }
}
