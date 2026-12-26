//! The router's two calls: what a turn needs, and what it needs when the
//! conversation has a recent document. The fields are written in the order the
//! models were measured with.

use lattice_core::application::services::model_contract::ask::{Alone, Answered, Says};
use lattice_core::application::services::model_contract::shape::{
    Authored, Fields, Form, Value, Vocabulary,
};
use lattice_core::application::services::model_contract::shown::{Showing, Told};
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::shared::error::Result;
use lattice_core::shared::text::trimmed_non_empty;
use serde::{Deserialize, Serialize};

use super::{TriageDocumentAction, TurnIntent, UnifiedTurnTriage};

/// The turn as the prompt puts it: the definitions, the conversation, the message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct TurnPrompt(pub(super) Told<String>);

/// Asks what a turn needs.
pub(super) struct TurnNeedsCall;

impl Contract for TurnNeedsCall {
    const ID: ContractId = ContractId::new("turn-needs");
    type Input = TurnPrompt;
}

impl Answered for TurnNeedsCall {
    type Answer = Value<TurnIntent>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &TurnPrompt, _showing: &mut Showing<'_>) -> Result<Says> {
        Ok(Says::new("", &input.0 .0))
    }
}

/// Asks what a turn needs and what to do with the recent document.
pub(super) struct TurnTriageCall;

impl Contract for TurnTriageCall {
    const ID: ContractId = ContractId::new("turn-triage");
    type Input = TurnPrompt;
}

impl Answered for TurnTriageCall {
    type Answer = Value<UnifiedTurnTriage>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &TurnPrompt, _showing: &mut Showing<'_>) -> Result<Says> {
        Ok(Says::new("", &input.0 .0))
    }
}

impl Vocabulary for TriageDocumentAction {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("none", Self::None),
        ("use_last_document", Self::UseLastDocument),
        ("new_search", Self::NewSearch),
        ("clarify", Self::Clarify),
    ];
}

/// The fields both answers open with.
fn needs_form() -> Form {
    Form::new()
        .flag("needsKnowledgeBase")
        .flag("needsWeb")
        .flag("isFollowup")
        .text("standaloneQuestion")
}

/// The intent as the model gave it: `TurnIntent::settled` clamps the
/// confidence, since not every provider's structured output takes a range.
fn read_needs(fields: &mut Fields<'_, '_>) -> Option<TurnIntent> {
    Some(TurnIntent {
        needs_knowledge_base: fields.flag("needsKnowledgeBase")?,
        needs_web: fields.flag("needsWeb")?,
        is_followup: fields.flag("isFollowup")?,
        standalone_question: fields.text("standaloneQuestion"),
        confidence: fields.real("confidence")?,
    })
}

impl Authored for TurnIntent {
    fn form() -> Form {
        needs_form().real("confidence")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        read_needs(fields)
    }
}

impl Authored for UnifiedTurnTriage {
    fn form() -> Form {
        needs_form()
            .word::<TriageDocumentAction>("documentAction")
            .text("clarifyQuestion")
            .text("rationale")
            .real("confidence")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        let intent = read_needs(fields)?;
        // A provider that cannot hold the answer to the schema may leave the
        // action out; what the turn needs then settles it.
        let document_action = fields.word("documentAction").unwrap_or(
            if intent.needs_knowledge_base || intent.is_followup {
                TriageDocumentAction::NewSearch
            } else {
                TriageDocumentAction::None
            },
        );
        Some(Self {
            intent,
            document_action,
            clarify_question: trimmed_non_empty(fields.text("clarifyQuestion")),
            rationale: trimmed_non_empty(fields.text("rationale")),
            used_fallback: false,
        })
    }
}
