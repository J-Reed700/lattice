//! What the user may do to a claim, one rule for the review's cards and for
//! the service that carries the action out.

use lattice_core::domain::learning::claim_review::{
    ClaimActionKind, ClaimEvent, ClaimLedgerEntry, UnitKind, UserAction,
};
use lattice_core::shared::edits::NewestEdit;
use lattice_core::shared::error::{AppError, Result};

use super::published_restore::{ended_by_section_edit, undoable_in_published};

pub(super) const ONLY_SECTION: &str = "Only a section's text can be changed in a published lesson.";

const EDITED_THE_SECTION: &str =
    "This changed when you edited the section. Edit the section again to change it back.";
const EDITED_THE_QUESTION: &str =
    "This changed when you edited the question. Edit the question again to change it back.";

const PUBLISHED: &str = "This lesson is published. Prepare it again to do that.";

/// Whether the claim is in a section's body, the one text a published
/// lesson's claim can be edited or removed in.
pub(super) fn in_section_body(entry: &ClaimLedgerEntry) -> bool {
    let location = entry.location();
    location.unit_kind == UnitKind::Block && location.field == "body"
}

/// The actions the claim offers now.
pub(super) fn offered(
    entry: &ClaimLedgerEntry,
    published: bool,
    newest: Option<&NewestEdit>,
) -> Result<Vec<ClaimActionKind>> {
    let mut actions = Vec::new();
    for action in entry.available_actions() {
        if !published || offered_when_published(entry, action, newest)? {
            actions.push(action);
        }
    }
    Ok(actions)
}

/// Whether the claim's last user event is an Accept, the one thing a
/// published lesson's undo takes back from the ledger alone.
fn undoes_an_accept(entry: &ClaimLedgerEntry) -> bool {
    entry
        .undo_target()
        .and_then(|ordinal| {
            entry
                .events()
                .iter()
                .find(|record| record.ordinal == ordinal)
        })
        .is_some_and(|record| {
            matches!(
                record.event,
                ClaimEvent::UserAction {
                    action: UserAction::Confirm { .. },
                    ..
                }
            )
        })
}

fn offered_when_published(
    entry: &ClaimLedgerEntry,
    action: ClaimActionKind,
    newest: Option<&NewestEdit>,
) -> Result<bool> {
    if action.writes_section_text() {
        return Ok(in_section_body(entry));
    }
    match action {
        ClaimActionKind::Confirm | ClaimActionKind::Unconfirm | ClaimActionKind::AttachEvidence => {
            Ok(true)
        }
        ClaimActionKind::Undo => {
            if undoes_an_accept(entry) {
                return Ok(true);
            }
            undoable_in_published(entry, newest)
        }
        ClaimActionKind::ResearchWithHint => Ok(false),
        other => {
            debug_assert!(!other.writes_section_text());
            Ok(false)
        }
    }
}

/// Why `action` is not carried out on a published lesson's claim; `None`
/// when it is offered, or the ledger/pipeline decides it.
pub(super) fn refusal(entry: &ClaimLedgerEntry, action: ClaimActionKind) -> Option<AppError> {
    if action == ClaimActionKind::Undo {
        if ended_by_section_edit(entry) {
            let on_question = matches!(
                entry.location().unit_kind,
                UnitKind::Question | UnitKind::AnswerKey
            );
            let text = if on_question {
                EDITED_THE_QUESTION
            } else {
                EDITED_THE_SECTION
            };
            return Some(AppError::InvalidState(text.into()));
        }
        return None;
    }
    if !entry.allows(action) || matches!(offered_when_published(entry, action, None), Ok(true)) {
        return None;
    }
    Some(if action.writes_section_text() {
        AppError::InvalidInput(ONLY_SECTION.into())
    } else {
        AppError::InvalidState(PUBLISHED.into())
    })
}
