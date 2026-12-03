//! Undoing published-lesson claim text actions through `ContentEdits::revert_in`.

use std::collections::{HashMap, HashSet};

use lattice_core::domain::learning::claim_review::{ClaimEvent, ClaimId, ClaimLedgerEntry};
use lattice_core::shared::edits::{
    ContentEdits, EditOrigin, NewestEdit, RevertContentEditRequest, Uncommitted,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use uuid::Uuid;

use super::edit_reactor::ReceiptStep;
use super::published_edit::UNDO_BLOCKED;
use super::published_restore::{action_unit, claims_receipt, last_user_event, receipt_holds};
use crate::edits::keys;

/// Returns `Some(ordinal)` when `entry`'s undo target is a published claim
/// action that changed a section's body text.
pub(super) fn text_undo_ordinal(entry: &ClaimLedgerEntry) -> Option<u32> {
    let (ordinal, event) = last_user_event(entry)?;
    matches!(
        event,
        ClaimEvent::UserAction { action, .. } if action.writes_section_text()
    )
    .then_some(ordinal)
}

async fn revert_edit_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    newest: NewestEdit,
) -> Result<Uncommitted> {
    edits
        .revert_in(
            tx,
            &RevertContentEditRequest {
                revert_id: Uuid::new_v4().to_string(),
                edit_id: newest.edit_id,
                expected_revision: newest.revision,
                and_later: false,
            },
        )
        .await
}

/// Undoes one published claim text action via `ContentEdits::revert_in`, or
/// returns `InvalidState(UNDO_BLOCKED)`.
pub(super) async fn revert_single_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    lesson_id: &str,
    entry: &ClaimLedgerEntry,
    ordinal: u32,
    ended: &mut HashSet<ClaimId>,
) -> Result<Uncommitted> {
    let unit = action_unit(entry);
    let content = keys::section_ref(lesson_id, unit);
    let mut list = edits
        .newest(&mut tx.reading(), &[content], keys::CLAIMS_REACTOR)
        .await?;
    let Some(newest) = list.pop() else {
        return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
    };
    if !receipt_holds(&newest, entry.claim_id(), ordinal)? {
        return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
    }
    if let Some(receipt) = claims_receipt(&newest)? {
        for (id, _) in receipt.recorded.acted {
            ended.insert(id);
        }
    }
    revert_edit_in(tx, edits, newest).await
}

/// Undoes a batch of published text-changing claim actions per unit, newest edit first.
/// Refuses with `InvalidState(UNDO_BLOCKED)` if any requested statement cannot be reached
/// or if any other claim acted with a reverted edit is absent from `requested`.
pub(super) async fn revert_batch_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    lesson_id: &str,
    targets: &[(&ClaimLedgerEntry, u32)],
) -> Result<Vec<Uncommitted>> {
    let mut by_unit: HashMap<usize, HashMap<ClaimId, u32>> = HashMap::new();
    let mut units = Vec::new();
    for &(entry, ordinal) in targets {
        let unit = action_unit(entry);
        let group = by_unit.entry(unit).or_insert_with(|| {
            units.push(unit);
            HashMap::new()
        });
        group.insert(entry.claim_id().clone(), ordinal);
    }

    let mut uncommitted = Vec::new();
    for unit in units {
        let content = keys::section_ref(lesson_id, unit);
        let Some(mut remaining) = by_unit.remove(&unit) else {
            continue;
        };
        while !remaining.is_empty() {
            let mut list = edits
                .newest(
                    &mut tx.reading(),
                    std::slice::from_ref(&content),
                    keys::CLAIMS_REACTOR,
                )
                .await?;
            let Some(newest) = list.pop() else {
                return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
            };
            if !newest.unbroken || !matches!(newest.origin, EditOrigin::Action { .. }) {
                return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
            }
            let Some(receipt) = claims_receipt(&newest)?
                .filter(|r| r.step != ReceiptStep::Reverted && !r.recorded.acted.is_empty())
            else {
                return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
            };
            let all_requested = receipt
                .recorded
                .acted
                .iter()
                .all(|(id, ord)| remaining.get(id) == Some(ord));
            if !all_requested {
                return Err(AppError::InvalidState(UNDO_BLOCKED.into()));
            }
            let pending = revert_edit_in(tx, edits, newest).await?;
            uncommitted.push(pending);
            for (id, _) in receipt.recorded.acted {
                remaining.remove(&id);
            }
        }
    }
    Ok(uncommitted)
}
