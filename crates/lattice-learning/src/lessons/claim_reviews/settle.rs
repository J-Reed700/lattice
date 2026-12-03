//! Shared claim-action resolution types and settlement into checker examples
//! and trust calibration.

use lattice_core::domain::learning::claim_review::{
    ClaimEvent, ClaimLedgerEntry, Ledger, LessonReview, TrustVerdict, UserAction,
};
use lattice_core::domain::provenance::ClaimKind;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::WriteTx;

use super::checker_examples::{CheckerExamples, LabelSource};
use super::repository::shown_passages_in;
use crate::references::trust::outcomes::{self, VerdictScope};

/// One claim's event, the accuracy label it gives (§15) or, on Undo, the
/// label it takes back (`unlabel`), and the verdict calibration records
/// (`trust`) or forgets on Undo (`forget`).
pub(super) struct Resolution {
    pub(super) event: ClaimEvent,
    pub(super) label: Option<LabelSource>,
    pub(super) unlabel: Option<LabelSource>,
    pub(super) trust: Option<TrustVerdict>,
    pub(super) forget: Option<TrustVerdict>,
}

/// A claim and the action checked for it, ready to write.
pub(super) struct Planned<'a> {
    pub(super) entry: &'a ClaimLedgerEntry,
    pub(super) resolution: Resolution,
}

/// The event of a user's `action`, the accuracy label it gives and the
/// verdict calibration records.
pub(super) fn user_resolution(
    action: UserAction,
    note: Option<String>,
    label: Option<LabelSource>,
) -> Resolution {
    let trust = match &action {
        UserAction::Confirm { .. } => Some(TrustVerdict::Confirm),
        UserAction::Edit { .. } => Some(TrustVerdict::Edit),
        UserAction::Remove => Some(TrustVerdict::Remove),
        _ => None,
    };
    Resolution {
        event: ClaimEvent::UserAction { action, note },
        label,
        unlabel: None,
        trust,
        forget: None,
    }
}

/// Adds the kinds in `more` that `kinds` lacks.
pub(super) fn add_kinds(kinds: &mut Vec<ClaimKind>, more: Vec<ClaimKind>) {
    for kind in more {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
}

/// What a written claim gives the checker examples and trust calibration, on
/// the unit of work that wrote it. Returns the kinds whose bar the outcomes moved.
pub(super) async fn settle_in(
    tx: &mut WriteTx,
    review: &LessonReview,
    lesson_id: &str,
    item: &Planned<'_>,
) -> Result<Vec<ClaimKind>> {
    let Planned { entry, resolution } = item;
    if let Some(source) = resolution.unlabel {
        CheckerExamples::forget_in(tx, &entry.claim_id().0, source).await?;
    }
    if let Some(label) = resolution.label {
        let shown = shown_passages_in(tx, lesson_id).await?;
        let passages = shown.get(entry.claim_id()).cloned().unwrap_or_default();
        CheckerExamples::record_human_verdict_in(
            tx,
            &review.program_id,
            lesson_id,
            entry,
            &passages,
            label,
        )
        .await?;
    }
    let scope = VerdictScope {
        program_id: &review.program_id,
        lesson_id,
    };
    let mut moved = Vec::new();
    if let Some(verdict) = resolution.trust {
        add_kinds(
            &mut moved,
            outcomes::record_in(tx, scope, entry, verdict).await?,
        );
    }
    if let Some(verdict) = resolution.forget {
        add_kinds(
            &mut moved,
            outcomes::forget_in(tx, &entry.claim_id().0, verdict).await?,
        );
    }
    Ok(moved)
}

/// Settles each ending on the edit's own unit of work.
pub(super) async fn settle_planned_in(
    tx: &mut WriteTx,
    ledger: &Ledger,
    lesson_id: &str,
    planned: &[Planned<'_>],
) -> Result<Vec<ClaimKind>> {
    let Some(review) = &ledger.review else {
        return Ok(Vec::new());
    };
    let mut moved = Vec::new();
    for item in planned {
        let kinds = settle_in(tx, review, lesson_id, item).await?;
        add_kinds(&mut moved, kinds);
    }
    Ok(moved)
}
