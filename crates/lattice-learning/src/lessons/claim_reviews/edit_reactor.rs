//! Derived-data reactor keeping the claim ledger, verification report, and
//! teaching-findings change markers in sync with `learning.section` and
//! `learning.question` edits, claim actions, and reverts.

mod section_edit;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::domain::learning::claim_review::{
    Actor, ClaimEvent, ClaimId, ClaimLedgerEntry, ClaimState, EventProvenance, LessonReview,
    LessonReviewState, PutPlace, UnitKind, UserAction,
};
use lattice_core::domain::provenance::ClaimKind;
use lattice_core::shared::edits::{
    Change, Consequence, EditActionName, EditOrigin, EditReactor, EditRegistry, Reaction,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, Reading, WriteTx};
use lattice_core::shared::text::selector::TextSelector;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use self::section_edit::{endings, record_edit, EditRecord, Ending};
use super::published_edit::{self, update_report, EditPlan, Recorded};
use super::published_remove::{self, RemovePlan};
use super::published_restore::{self, RestorePlan};
use super::published_rewrite::{self, FieldPlan, Written};
use super::repository::{
    append_in, blocks, bump_revision, load_in, teaching_findings as findings_repo,
};
use super::settle::settle_planned_in;
use super::trust_changed::redecide_kinds;
use crate::edits::keys::{self, affected};
use crate::edits::question::{ledger_unit, question_fields};

/// Section-text-changing subset of [`UserAction`] routed through `ContentEdits`.
#[derive(Debug, Clone)]
pub(super) enum PublishedTextAction {
    Edit {
        before: String,
        after: String,
    },
    Remove,
    PutBack {
        sentence: String,
        edited: bool,
        place: PutPlace,
    },
    RestoreOriginal {
        original: String,
        rewrite: String,
    },
}

impl PublishedTextAction {
    /// Exhaustively extracts the text-changing action if `action` modifies section text.
    pub(super) fn of(action: &UserAction) -> Option<Self> {
        match action {
            UserAction::Edit { before, after } => Some(Self::Edit {
                before: before.clone(),
                after: after.clone(),
            }),
            UserAction::Remove => Some(Self::Remove),
            UserAction::PutBack {
                sentence,
                edited,
                place,
            } => Some(Self::PutBack {
                sentence: sentence.clone(),
                edited: *edited,
                place: place.clone(),
            }),
            UserAction::RestoreOriginal { original, rewrite } => Some(Self::RestoreOriginal {
                original: original.clone(),
                rewrite: rewrite.clone(),
            }),
            UserAction::Confirm { .. }
            | UserAction::Unconfirm
            | UserAction::ResearchWithHint { .. } => None,
        }
    }

    fn into_event(self) -> ClaimEvent {
        let action = match self {
            Self::Edit { before, after } => UserAction::Edit { before, after },
            Self::Remove => UserAction::Remove,
            Self::PutBack {
                sentence,
                edited,
                place,
            } => UserAction::PutBack {
                sentence,
                edited,
                place,
            },
            Self::RestoreOriginal { original, rewrite } => {
                UserAction::RestoreOriginal { original, rewrite }
            }
        };
        ClaimEvent::UserAction { action, note: None }
    }

    pub(super) fn target_unit(&self, entry: &ClaimLedgerEntry) -> usize {
        match self {
            Self::PutBack { place, .. } => place.unit_index,
            Self::Edit { .. } | Self::Remove | Self::RestoreOriginal { .. } => {
                entry.location().unit_index
            }
        }
    }
}

/// Planned claim-review text change ready to send through `ContentEdits::apply_in`.
pub(super) struct PlannedAction {
    pub action_name: EditActionName,
    pub new_body: String,
    pub fragment: Option<TextSelector>,
    pub context: Value,
}

/// Explicit planned context supplied by claim-review actions when editing a section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClaimsContext {
    Edit(EditPlan),
    Remove(RemovePlan),
    Restore(Box<RestorePlan>),
}

/// Which ledger mutation produced a [`ClaimsReceipt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReceiptStep {
    TakenOut,
    WrittenOver,
    WrittenBack,
    Rewritten,
    Reverted,
}

/// Receipt recorded on `content_edits` for reversible ledger mutations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClaimsReceipt {
    #[serde(flatten)]
    pub recorded: Recorded,
    pub step: ReceiptStep,
}

pub(super) const ACTED_SINCE: &str =
    "A statement this change ended was acted on since. Undo that action in the review, then undo this change.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowUp {
    kinds: Vec<ClaimKind>,
}

struct FieldDiff {
    field: String,
    kind: UnitKind,
    title_rule: bool,
    before: String,
    after: String,
}

struct ResolvedUnit {
    lesson_id: String,
    unit_index: usize,
    section: bool,
    site: &'static str,
    site_index: usize,
    after_title: String,
    after_body: String,
    fields: Vec<FieldDiff>,
}

struct ClaimsReactor {
    database: Database,
}

pub(crate) fn register(registry: &mut EditRegistry, database: &Database) -> Result<()> {
    registry.add_reactor(Arc::new(ClaimsReactor {
        database: database.clone(),
    }))
}

/// Plans one published text-changing claim action once, producing the new body,
/// target fragment, action name, and serialized reactor context.
pub(super) fn plan_claim_action(
    claims: &[ClaimLedgerEntry],
    entry: &ClaimLedgerEntry,
    action: PublishedTextAction,
    body: &str,
) -> Result<PlannedAction> {
    let id = entry.claim_id();
    let (action_name, new_body, fragment_span, context) = match &action {
        PublishedTextAction::Edit { before, after } => {
            let plan = published_edit::plan(claims, id, before, after, body)?;
            let new_body = plan.new_body.clone();
            let range = plan.range;
            (
                EditActionName::ClaimEdit,
                new_body,
                Some(range),
                ClaimsContext::Edit(plan),
            )
        }
        PublishedTextAction::Remove => {
            let plan = published_remove::plan(claims, id, body)?;
            let new_body = plan.new_body.clone();
            let range = plan.range;
            (
                EditActionName::ClaimRemove,
                new_body,
                Some(range),
                ClaimsContext::Remove(plan),
            )
        }
        PublishedTextAction::PutBack { .. } => {
            let event = action.clone().into_event();
            let plan = published_restore::plan(claims, entry, &event, body)?;
            let new_body = plan.new_body.clone();
            (
                EditActionName::ClaimPutBack,
                new_body,
                None,
                ClaimsContext::Restore(Box::new(plan)),
            )
        }
        PublishedTextAction::RestoreOriginal { .. } => {
            let event = action.clone().into_event();
            let plan = published_restore::plan(claims, entry, &event, body)?;
            let new_body = plan.new_body.clone();
            let range = plan.range;
            (
                EditActionName::ClaimRestore,
                new_body,
                Some(range),
                ClaimsContext::Restore(Box::new(plan)),
            )
        }
    };
    let fragment = fragment_span.and_then(|(start, end)| TextSelector::of(body, start, end));
    Ok(PlannedAction {
        action_name,
        new_body,
        fragment,
        context: serde_json::to_value(context)?,
    })
}

/// Plans an ad-hoc teaching-note sentence removal once.
pub(super) fn plan_sentence_removal(
    claims: &[ClaimLedgerEntry],
    unit: usize,
    sentence: &str,
    body: &str,
) -> Result<PlannedAction> {
    let plan = published_remove::plan_sentence(claims, unit, sentence, body)?;
    let new_body = plan.new_body.clone();
    let fragment = TextSelector::of(body, plan.range.0, plan.range.1);
    Ok(PlannedAction {
        action_name: EditActionName::ClaimRemoveSentence,
        new_body,
        fragment,
        context: serde_json::to_value(ClaimsContext::Remove(plan))?,
    })
}

fn provenance(review: &LessonReview, at: i64) -> EventProvenance {
    EventProvenance {
        actor: Actor::User,
        at,
        job_id: None,
        app_version: env!("CARGO_PKG_VERSION").into(),
        checker_model: Some(review.checker_model.clone()),
    }
}

fn pair_question_fields(
    before: Vec<(String, String)>,
    after: Vec<(String, String)>,
) -> Vec<FieldDiff> {
    let mut names: Vec<String> = before.iter().map(|(name, _)| name.clone()).collect();
    for (name, _) in &after {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    let lookup = |list: &[(String, String)], key: &str| -> String {
        list.iter()
            .find(|(name, _)| name == key)
            .map(|(_, val)| val.clone())
            .unwrap_or_default()
    };
    names
        .into_iter()
        .map(|field| {
            let kind = UnitKind::of(false, &field);
            let before_val = lookup(&before, &field);
            let after_val = lookup(&after, &field);
            FieldDiff {
                field,
                kind,
                title_rule: kind == UnitKind::Question,
                before: before_val,
                after: after_val,
            }
        })
        .collect()
}

async fn resolve_unit(unit: &mut Reading<'_>, change: &Change<'_>) -> Result<Option<ResolvedUnit>> {
    if change.content.kind == keys::SECTION {
        let Some((lesson_id, ordinal)) = keys::section_key(&change.content.key) else {
            return Ok(None);
        };
        let get_str = |doc: &Value, key: &str| {
            doc.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let before_title = get_str(change.before, "title");
        let before_body = get_str(change.before, "body");
        let after_title = get_str(change.after, "title");
        let after_body = get_str(change.after, "body");
        return Ok(Some(ResolvedUnit {
            lesson_id: lesson_id.to_owned(),
            unit_index: ordinal,
            section: true,
            site: "section",
            site_index: ordinal,
            after_title: after_title.clone(),
            after_body: after_body.clone(),
            fields: vec![
                FieldDiff {
                    field: "title".into(),
                    kind: UnitKind::Block,
                    title_rule: true,
                    before: before_title,
                    after: after_title,
                },
                FieldDiff {
                    field: "body".into(),
                    kind: UnitKind::Block,
                    title_rule: false,
                    before: before_body,
                    after: after_body,
                },
            ],
        }));
    }
    if change.content.kind == keys::QUESTION {
        let Some(lu) = ledger_unit(&mut *unit, &change.content.key).await? else {
            return Ok(None);
        };
        let sections = usize::try_from(blocks::section_count(&mut *unit, &lu.lesson_id).await?)
            .unwrap_or(usize::MAX);
        let site_index = lu.unit_index.saturating_sub(sections);
        let (_, _, before_fields) = question_fields(lu.format, change.before);
        let (after_title, after_body, after_fields) = question_fields(lu.format, change.after);
        return Ok(Some(ResolvedUnit {
            lesson_id: lu.lesson_id,
            unit_index: lu.unit_index,
            section: false,
            site: "question",
            site_index,
            after_title,
            after_body,
            fields: pair_question_fields(before_fields, after_fields),
        }));
    }
    Ok(None)
}

struct RewritePlan<'a> {
    ending: Vec<Ending<'a>>,
    written: Vec<(&'a str, UnitKind, Written)>,
}

fn plan_rewrite<'a>(claims: &'a [ClaimLedgerEntry], unit: &'a ResolvedUnit) -> RewritePlan<'a> {
    let mut plans: Vec<(&FieldDiff, FieldPlan)> = Vec::new();
    for diff in &unit.fields {
        if diff.before == diff.after {
            continue;
        }
        let mut planned = published_rewrite::plan(
            claims,
            unit.unit_index,
            unit.section,
            &diff.field,
            &diff.before,
            &diff.after,
        );
        if diff.title_rule && planned.edited.is_empty() {
            planned.written.clear();
        }
        plans.push((diff, planned));
    }
    let mut ending = Vec::new();
    let mut written = Vec::new();
    for (diff, planned) in plans {
        ending.extend(endings(claims, &planned, &diff.before));
        for item in planned.written {
            written.push((diff.field.as_str(), diff.kind, item));
        }
    }
    RewritePlan { ending, written }
}

fn checked_consequences(ending: &[Ending<'_>]) -> Vec<Consequence> {
    let count = ending
        .iter()
        .filter(|item| matches!(item.entry.state(), ClaimState::ResolvedByEvidence { .. }))
        .count();
    if count == 0 {
        return Vec::new();
    }
    let message = if count == 1 {
        "Saving changes 1 statement that was checked against the sources. What you write is marked as written by you, not checked.".into()
    } else {
        format!(
            "Saving changes {count} statements that were checked against the sources. What you write is marked as written by you, not checked."
        )
    };
    vec![Consequence {
        code: "claims.checked_statements".into(),
        message,
        related: Vec::new(),
    }]
}

fn reverted_receipt_of(change: &Change<'_>) -> Result<Option<ClaimsReceipt>> {
    if !matches!(change.origin, EditOrigin::Revert { .. }) {
        return Ok(None);
    }
    let Some(raw) = change.reverted_receipt else {
        return Ok(None);
    };
    let receipt: ClaimsReceipt = serde_json::from_value(raw.clone())?;
    Ok((receipt.step != ReceiptStep::Reverted).then_some(receipt))
}

async fn apply_action(
    tx: &mut WriteTx,
    program_id: &str,
    lesson_id: &str,
    context: &Value,
    user: &EventProvenance,
) -> Result<ClaimsReceipt> {
    let parsed: ClaimsContext = serde_json::from_value(context.clone())?;
    let (recorded, step) = match parsed {
        ClaimsContext::Edit(plan) => (
            published_edit::record_in(tx, program_id, lesson_id, &plan, user).await?,
            ReceiptStep::WrittenOver,
        ),
        ClaimsContext::Remove(plan) => (
            published_remove::record_in(tx, program_id, lesson_id, &plan, user).await?,
            ReceiptStep::TakenOut,
        ),
        ClaimsContext::Restore(plan) => (
            published_restore::record_in(tx, program_id, lesson_id, &plan, user).await?,
            ReceiptStep::WrittenBack,
        ),
    };
    Ok(ClaimsReceipt { recorded, step })
}

async fn apply_revert(
    tx: &mut WriteTx,
    program_id: &str,
    unit: &ResolvedUnit,
    ledger_claims: &[ClaimLedgerEntry],
    change: &Change<'_>,
    receipt: &ClaimsReceipt,
    user: &EventProvenance,
) -> Result<ClaimsReceipt> {
    for (claim_id, ordinal) in &receipt.recorded.acted {
        let entry = ledger_claims
            .iter()
            .find(|entry| entry.claim_id() == claim_id)
            .ok_or_else(|| AppError::InvalidState(ACTED_SINCE.into()))?;
        if entry.undo_target() != Some(*ordinal) {
            return Err(AppError::InvalidState(ACTED_SINCE.into()));
        }
        append_in(
            tx,
            &unit.lesson_id,
            entry.claim_id(),
            user.clone(),
            ClaimEvent::Undone {
                event_ordinal: *ordinal,
            },
        )
        .await?;
    }
    let machine = user.as_machine();
    for claim_id in &receipt.recorded.created {
        let superseded = ClaimEvent::Superseded {
            successor: None,
            by: Actor::User,
        };
        append_in(tx, &unit.lesson_id, claim_id, machine.clone(), superseded).await?;
    }
    let written_set: HashSet<String> = receipt
        .recorded
        .created
        .iter()
        .map(|id| id.0.clone())
        .collect();
    let mut all_claims: HashSet<String> = receipt
        .recorded
        .acted
        .iter()
        .map(|(id, _)| id.0.clone())
        .collect();
    all_claims.extend(written_set.iter().cloned());
    update_report(tx, program_id, &unit.lesson_id, |report| {
        match receipt.step {
            ReceiptStep::TakenOut => {
                report.taken_back(unit.unit_index, &unit.after_body, &all_claims);
            }
            ReceiptStep::WrittenOver | ReceiptStep::WrittenBack => {
                report.written_out(unit.unit_index, &unit.after_body, &all_claims);
            }
            ReceiptStep::Rewritten => {
                let reverted_id = match change.origin {
                    EditOrigin::Revert { edit_id } => edit_id.as_str(),
                    _ => "",
                };
                report.rewritten_back(
                    unit.unit_index,
                    &unit.after_title,
                    &unit.after_body,
                    reverted_id,
                    &written_set,
                );
            }
            ReceiptStep::Reverted => {}
        }
    })
    .await?;
    Ok(ClaimsReceipt {
        recorded: Recorded::default(),
        step: ReceiptStep::Reverted,
    })
}

async fn finish_reaction(
    tx: &mut WriteTx,
    unit: &ResolvedUnit,
    review: &LessonReview,
    at: i64,
    receipt: ClaimsReceipt,
    consequences: Vec<Consequence>,
    follow_up: Option<Value>,
) -> Result<Reaction> {
    findings_repo::mark_part_changed(tx, &unit.lesson_id, unit.site, unit.site_index, at).await?;
    bump_revision(tx, &unit.lesson_id).await?;
    if review.state == LessonReviewState::Ready {
        crate::assessment_repository::sync_disputed_questions_in(tx, &unit.lesson_id).await?;
    }
    Ok(Reaction {
        receipt: Some(serde_json::to_value(receipt)?),
        affected: vec![affected::CLAIMS.into()],
        consequences,
        follow_up,
    })
}

#[async_trait]
impl EditReactor for ClaimsReactor {
    fn name(&self) -> &'static str {
        keys::CLAIMS_REACTOR
    }

    fn kinds(&self) -> &'static [&'static str] {
        &[keys::SECTION, keys::QUESTION]
    }

    async fn preview(
        &self,
        unit: &mut Reading<'_>,
        change: &Change<'_>,
    ) -> Result<Vec<Consequence>> {
        let Some(resolved) = resolve_unit(&mut *unit, change).await? else {
            return Ok(Vec::new());
        };
        let ledger = load_in(&mut *unit, &resolved.lesson_id).await?;
        if ledger.review.is_none() {
            return Ok(Vec::new());
        }
        let plan = plan_rewrite(&ledger.claims, &resolved);
        Ok(checked_consequences(&plan.ending))
    }

    async fn apply(&self, tx: &mut WriteTx, change: &Change<'_>) -> Result<Reaction> {
        let Some(unit) = resolve_unit(&mut tx.reading(), change).await? else {
            return Ok(Reaction::default());
        };
        let ledger = load_in(&mut *tx, &unit.lesson_id).await?;
        let Some(review) = &ledger.review else {
            findings_repo::mark_part_changed(
                tx,
                &unit.lesson_id,
                unit.site,
                unit.site_index,
                change.at,
            )
            .await?;
            return Ok(Reaction {
                affected: vec![affected::CLAIMS.into()],
                ..Reaction::default()
            });
        };
        let user = provenance(review, change.at);
        if let Some(receipt) = reverted_receipt_of(change)? {
            let reverted = apply_revert(
                tx,
                &review.program_id,
                &unit,
                &ledger.claims,
                change,
                &receipt,
                &user,
            )
            .await?;
            return finish_reaction(tx, &unit, review, change.at, reverted, Vec::new(), None).await;
        }
        if let Some(context) = change.context {
            let receipt =
                apply_action(tx, &review.program_id, &unit.lesson_id, context, &user).await?;
            return finish_reaction(tx, &unit, review, change.at, receipt, Vec::new(), None).await;
        }
        let plan = plan_rewrite(&ledger.claims, &unit);
        let consequences = checked_consequences(&plan.ending);
        let written_refs: Vec<(&str, UnitKind, &Written)> = plan
            .written
            .iter()
            .map(|(field, kind, item)| (*field, *kind, item))
            .collect();
        let EditRecord { planned, recorded } = record_edit(
            tx,
            &unit.lesson_id,
            unit.unit_index,
            &written_refs,
            &plan.ending,
            &user,
        )
        .await?;
        let ended: HashSet<String> = plan
            .ending
            .iter()
            .map(|item| item.entry.claim_id().0.clone())
            .collect();
        let report_written: Vec<(&str, &ClaimId)> = plan
            .written
            .iter()
            .map(|(_, _, item)| (item.text.as_str(), &item.successor))
            .collect();
        update_report(tx, &review.program_id, &unit.lesson_id, |report| {
            report.rewritten(&crate::content_verification::Rewritten {
                unit: unit.unit_index,
                new_title: &unit.after_title,
                new_body: &unit.after_body,
                ended: &ended,
                written: &report_written,
                at: change.at,
                edit_id: change.edit_id,
            })
        })
        .await?;
        let moved = settle_planned_in(tx, &ledger, &unit.lesson_id, &planned).await?;
        let follow_up = (!moved.is_empty()).then(|| json!({ "kinds": moved }));
        let receipt = ClaimsReceipt {
            recorded,
            step: ReceiptStep::Rewritten,
        };
        finish_reaction(
            tx,
            &unit,
            review,
            change.at,
            receipt,
            consequences,
            follow_up,
        )
        .await
    }

    async fn after_commit(&self, follow_up: &Value) -> Result<()> {
        let parsed: FollowUp = serde_json::from_value(follow_up.clone())?;
        redecide_kinds(&self.database, parsed.kinds).await?;
        Ok(())
    }
}
