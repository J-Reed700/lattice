//! Reverting content edits and tracking standing/unbroken edit chains.

use super::super::ops::apply_ops;
use super::super::registry::EditRegistry;
use super::super::store::{self, StoredEditRow};
use super::super::types::{
    ContentEditOutcome, ContentRef, EditOrigin, RevertContentEditRequest, Uncommitted,
};
use super::{
    check_idempotency, load_editable, write_step, StepContext, StepState, WriteStep,
    CONFLICT_MESSAGE,
};
use crate::shared::error::{AppError, Result};
use crate::shared::persistence::WriteTx;

const REPLACED_MESSAGE: &str =
    "This was replaced after that change, so the change can't be undone.";
const ALREADY_UNDONE_MESSAGE: &str = "That change was already undone.";
const LATER_CHANGES_MESSAGE: &str =
    "Later changes were made to this. Undo them first, or undo them together.";
const CHANGED_AFTER_UNDO_MESSAGE: &str =
    "This changed after that was undone. Undo the later changes first, then redo it.";

pub(super) fn standing_edits(rows: &[StoredEditRow]) -> Vec<usize> {
    let mut stack: Vec<usize> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let pops_top = row.reverts_edit_id.as_deref().is_some_and(|reverted_id| {
            stack
                .last()
                .and_then(|&top_idx| rows.get(top_idx))
                .is_some_and(|top| top.id == reverted_id)
        });
        if pops_top {
            stack.pop();
        } else {
            stack.push(index);
        }
    }
    stack
}

pub(super) fn matches_revision(stored: &str, current: &str, compatible: &[String]) -> bool {
    stored == current || compatible.iter().any(|rev| rev == stored)
}

/// The `before_revision` to record when appending an edit so a chain crossing a
/// backwards-compatible `ContentKind` field addition stays unbroken.
pub(super) fn chain_before_revision(
    rows: &[StoredEditRow],
    current_revision: &str,
    compatible: &[String],
) -> String {
    if let Some(last) = rows.last() {
        if last.after_revision != current_revision
            && compatible.iter().any(|rev| rev == &last.after_revision)
        {
            return last.after_revision.clone();
        }
    }
    current_revision.to_owned()
}

pub(super) fn unbroken_from(
    rows: &[StoredEditRow],
    index: usize,
    current_revision: &str,
    compatible: &[String],
) -> bool {
    let Some(last) = rows.last() else {
        return false;
    };
    if !matches_revision(&last.after_revision, current_revision, compatible) {
        return false;
    }
    let Some(tail) = rows.get(index..) else {
        return false;
    };
    tail.windows(2).all(|pair| {
        let (Some(prev), Some(next)) = (pair.first(), pair.get(1)) else {
            return false;
        };
        prev.after_revision == next.before_revision
    })
}

pub(in crate::shared::edits) async fn revert_in(
    tx: &mut WriteTx,
    registry: &EditRegistry,
    app_version: &str,
    request: &RevertContentEditRequest,
) -> Result<Uncommitted> {
    let (request_sha256, replay) = check_idempotency(
        &mut tx.reading(),
        &request.revert_id,
        request,
        "This revert id was already used for another request.",
    )
    .await?;
    if let Some(uncommitted) = replay {
        return Ok(uncommitted);
    }

    let target = store::find_edit_by_id(&mut tx.reading(), &request.edit_id)
        .await?
        .ok_or_else(|| AppError::NotFound("That edit no longer exists.".into()))?;
    let content = ContentRef {
        kind: target.kind.clone(),
        key: target.content_key.clone(),
    };
    let (kind, loaded, current_rev) =
        load_editable(&mut tx.reading(), registry, &content, true).await?;
    if current_rev != request.expected_revision {
        return Err(AppError::Conflict(CONFLICT_MESSAGE.into()));
    }

    let rows = store::load_entity_edits(&mut tx.reading(), &content).await?;
    let Some(target_idx) = rows.iter().position(|row| row.id == target.id) else {
        return Err(AppError::NotFound("That edit no longer exists.".into()));
    };
    if rows
        .iter()
        .any(|row| row.reverts_edit_id.as_deref() == Some(target.id.as_str()))
    {
        return Err(AppError::InvalidState(ALREADY_UNDONE_MESSAGE.into()));
    }
    let compatible = kind.compatible_revisions(&loaded.document);
    if !unbroken_from(&rows, target_idx, &current_rev, &compatible) {
        return Err(AppError::InvalidState(REPLACED_MESSAGE.into()));
    }

    let standing = standing_edits(&rows);
    let to_revert: Vec<usize> = if standing.contains(&target_idx) {
        let later: Vec<usize> = standing
            .iter()
            .copied()
            .filter(|&idx| idx > target_idx)
            .rev()
            .collect();
        if !later.is_empty() && !request.and_later {
            return Err(AppError::InvalidState(LATER_CHANGES_MESSAGE.into()));
        }
        let mut order = later;
        order.push(target_idx);
        order
    } else {
        if !matches_revision(&target.after_revision, &current_rev, &compatible) {
            return Err(AppError::InvalidState(CHANGED_AFTER_UNDO_MESSAGE.into()));
        }
        vec![target_idx]
    };

    let next_seq = rows.last().map_or(1, |row| row.seq + 1);
    let chain_rev = chain_before_revision(&rows, &current_rev, &compatible);
    let mut state = StepState::new(loaded.document.clone(), chain_rev, next_seq, &kind);
    let ctx = StepContext {
        registry,
        kind: &kind,
        app_version,
        content: &content,
        loaded: &loaded,
    };
    let mut reverted = Vec::with_capacity(to_revert.len());

    for (pos, idx) in to_revert.into_iter().enumerate() {
        let Some(row) = rows.get(idx) else {
            return Err(AppError::NotFound("That edit no longer exists.".into()));
        };
        let (new_edit_id, row_sha) = if pos == 0 {
            (request.revert_id.clone(), request_sha256.as_str())
        } else {
            (uuid::Uuid::new_v4().to_string(), "")
        };
        let reverted_receipts = store::receipts_for_edit(&mut tx.reading(), &row.id).await?;
        let (after, new_inverse) = apply_ops(&state.doc, &loaded.form, &row.inverse)?;
        let origin = EditOrigin::Revert {
            edit_id: row.id.clone(),
        };
        write_step(
            tx,
            &ctx,
            &mut state,
            WriteStep {
                new_edit_id: &new_edit_id,
                origin: &origin,
                target: None,
                context: None,
                ops: &row.inverse,
                inverse: &new_inverse,
                after,
                reverts_edit_id: Some(&row.id),
                request_sha256: row_sha,
                reverted_receipts: Some(&reverted_receipts),
                saving: false,
            },
        )
        .await?;
        reverted.push(row.id.clone());
    }

    let outcome = ContentEditOutcome {
        edit_id: request.revert_id.clone(),
        changed: true,
        content,
        scope: loaded.scope,
        revision: state.rev,
        affected: state.affected,
        consequences: state.consequences,
        reverted,
    };
    store::set_outcome(tx, &request.revert_id, &outcome).await?;
    Ok(Uncommitted {
        outcome,
        follow_ups: state.follow_ups,
    })
}
