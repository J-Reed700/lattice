//! Applying published-lesson claim actions and teaching-note sentence removals
//! through `ContentEdits`.

use std::collections::HashSet;

use lattice_core::domain::learning::claim_review::{ClaimId, ClaimLedgerEntry, Ledger, Revision};
use lattice_core::shared::edits::{
    ContentAddress, ContentEditRequest, ContentEdits, ContentRef, EditOp, EditSource, Uncommitted,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use serde_json::{json, Value};
use uuid::Uuid;

use super::edit_reactor::{
    plan_claim_action, plan_sentence_removal, PlannedAction, PublishedTextAction,
};
use super::published_edit::{self, Recorded};
use super::published_restore::claims_receipt;
use super::repository::{bump_revision, load_in, revision_in};
use super::teaching_claims::removable_span;
use super::teaching_findings::TeachingFindingDto;
use crate::edits::keys;

/// Opens a published section's `/body` text and its current revision.
async fn open_section_body(
    edits: &ContentEdits,
    tx: &mut WriteTx,
    lesson_id: &str,
    unit: usize,
) -> Result<(ContentRef, String, String)> {
    let content = keys::section_ref(lesson_id, unit);
    let opened = edits.open_in(&mut tx.reading(), &content).await?;
    let body = opened
        .document
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok((content, opened.revision, body))
}

/// Applies one planned section-body edit through `ContentEdits::apply_in` and
/// returns the reactor's [`Recorded`] claim receipt alongside the uncommitted follow-up.
async fn apply_section_edit_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    content: ContentRef,
    expected_revision: String,
    planned: PlannedAction,
) -> Result<(Recorded, Uncommitted)> {
    let uncommitted = edits
        .apply_in(
            tx,
            &ContentEditRequest {
                edit_id: Uuid::new_v4().to_string(),
                content: content.clone(),
                expected_revision,
                ops: vec![EditOp::Replace {
                    path: "/body".into(),
                    value: json!(planned.new_body),
                }],
                source: EditSource::Action {
                    name: planned.action_name,
                },
                target: Some(ContentAddress {
                    content: content.clone(),
                    path: Some("/body".into()),
                    fragment: planned.fragment,
                }),
            },
            Some(&planned.context),
        )
        .await?;
    let mut list = edits
        .newest(&mut tx.reading(), &[content], keys::CLAIMS_REACTOR)
        .await?;
    let recorded = list
        .pop()
        .map(|newest| claims_receipt(&newest))
        .transpose()?
        .flatten()
        .map(|receipt| receipt.recorded)
        .ok_or_else(|| {
            AppError::InternalError("Missing claims receipt recorded by reactor".into())
        })?;
    Ok((recorded, uncommitted))
}

/// Reads the revision written by the reactor when `wrote_via_edits` is true, or
/// bumps the review revision directly when no edit went through `ContentEdits`.
pub(super) async fn finish_revision_in(
    tx: &mut WriteTx,
    lesson_id: &str,
    wrote_via_edits: bool,
    fallback: Revision,
) -> Result<Revision> {
    if wrote_via_edits {
        Ok(revision_in(&mut *tx, lesson_id).await?.unwrap_or(fallback))
    } else {
        bump_revision(tx, lesson_id).await
    }
}

/// Applies one published text-changing claim action (`Edit`, `Remove`, `PutBack`,
/// `RestoreOriginal`) through `ContentEdits::apply_in`, returning every claim
/// ended/acted by the reactor and the uncommitted follow-up.
pub(super) async fn apply_claim_action_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    lesson_id: &str,
    entry: &ClaimLedgerEntry,
    action: PublishedTextAction,
) -> Result<(Vec<ClaimId>, Uncommitted)> {
    let claims = load_in(&mut *tx, lesson_id).await?.claims;
    let unit = action.target_unit(entry);
    let (content, revision, body) = open_section_body(edits, tx, lesson_id, unit).await?;
    let planned = plan_claim_action(&claims, entry, action, &body)?;
    let (recorded, uncommitted) =
        apply_section_edit_in(tx, edits, content, revision, planned).await?;
    let ended = recorded.acted.into_iter().map(|(id, _)| id).collect();
    Ok((ended, uncommitted))
}

/// Applies an ad-hoc sentence removal (for a waiting note with no existing live
/// claim) through `ContentEdits::apply_in`, returning the created note claim ID,
/// all removed claim IDs, and the uncommitted follow-up.
pub(super) async fn apply_sentence_removal_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    lesson_id: &str,
    unit: usize,
    sentence: &str,
) -> Result<(ClaimId, Vec<ClaimId>, Uncommitted)> {
    let claims = load_in(&mut *tx, lesson_id).await?.claims;
    let (content, revision, body) = open_section_body(edits, tx, lesson_id, unit).await?;
    let planned = plan_sentence_removal(&claims, unit, sentence, &body)?;
    let (recorded, uncommitted) =
        apply_section_edit_in(tx, edits, content, revision, planned).await?;
    let created = recorded.created.into_iter().next().ok_or_else(|| {
        AppError::InternalError("Missing sentence claim created by reactor".into())
    })?;
    let removed = recorded.acted.into_iter().map(|(id, _)| id).collect();
    Ok((created, removed, uncommitted))
}

/// Applies all chosen teaching-note sentence removals through `ContentEdits`, returning
/// ended claims, claims settled via claim actions, the resulting revision, and follow-ups.
pub(super) async fn remove_note_sentences_in(
    tx: &mut WriteTx,
    edits: &ContentEdits,
    ledger: &Ledger,
    chosen: &[&TeachingFindingDto],
) -> Result<(Vec<ClaimId>, Vec<ClaimId>, Revision, Vec<Uncommitted>)> {
    let lesson_id = ledger.lesson_id.as_str();
    let mut ended: Vec<ClaimId> = Vec::new();
    let mut through_claims: Vec<ClaimId> = Vec::new();
    let mut taken: HashSet<(u32, String)> = HashSet::new();
    let mut uncommitted: Vec<Uncommitted> = Vec::new();
    let mut wrote_via_edits = false;
    for &finding in chosen {
        let (Some(unit), Some(sentence)) = (finding.unit_index, finding.sentence.as_deref()) else {
            continue;
        };
        let sentence = sentence.trim();
        if !taken.insert((unit, sentence.to_owned())) {
            continue;
        }
        let unit = usize::try_from(unit).unwrap_or(usize::MAX);
        let (_, _, body) = open_section_body(edits, tx, lesson_id, unit).await?;
        if removable_span(finding, &body).is_none() {
            return Err(AppError::InvalidInput(published_edit::CHANGED.into()));
        }
        let target = finding
            .claim_ids
            .iter()
            .map(|id| ClaimId(id.clone()))
            .find(|id| !ended.contains(id));
        let (target, mut others) = match target {
            Some(id) => {
                let Some(entry) = ledger.claims.iter().find(|entry| entry.claim_id() == &id) else {
                    continue;
                };
                let (step_ended, pending) =
                    apply_claim_action_in(tx, edits, lesson_id, entry, PublishedTextAction::Remove)
                        .await?;
                uncommitted.push(pending);
                wrote_via_edits = true;
                through_claims.push(id.clone());
                let others: Vec<ClaimId> = step_ended
                    .into_iter()
                    .filter(|other| other != &id)
                    .collect();
                (id, others)
            }
            None if finding.claim_ids.is_empty() => {
                let (target, others, pending) =
                    apply_sentence_removal_in(tx, edits, lesson_id, unit, sentence).await?;
                uncommitted.push(pending);
                wrote_via_edits = true;
                (target, others)
            }
            None => continue,
        };
        others.sort_by_key(|id| id.0.clone());
        for id in std::iter::once(target).chain(others) {
            if !ended.contains(&id) {
                ended.push(id);
            }
        }
    }
    let written = finish_revision_in(tx, lesson_id, wrote_via_edits, ledger.revision).await?;
    Ok((ended, through_claims, written, uncommitted))
}
