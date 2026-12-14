//! Core pipeline steps for opening, previewing, applying, reverting, and inspecting edits.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

use super::kind::{Change, ContentKind, Loaded};
use super::ops::apply_ops_preview;
use super::registry::EditRegistry;
use super::revision::{canonical_json, revision_of};
use super::rules::form_problems;
use super::store::{self, NewEditRow};
use super::types::{
    Consequence, ContentAddress, ContentEditPreview, ContentEditRequest, ContentRef, EditOp,
    EditOrigin, Editability, EditableContent, Uncommitted,
};
use crate::shared::error::{AppError, Result};
use crate::shared::hash::sha256_hex;
use crate::shared::persistence::{Reading, WriteTx};

mod apply;
mod history;
mod revert;

pub(super) use apply::apply_in;
pub(super) use history::{edited_paths, history, list, marks, moved, newest};
pub(super) use revert::revert_in;

const UNKNOWN_KIND: &str = "Nothing of that kind can be edited.";
const MISSING_ENTITY: &str = "That content no longer exists.";
const CONFLICT_MESSAGE: &str = "This changed since you opened it.";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn request_digest<T: Serialize>(request: &T) -> Result<String> {
    let value = serde_json::to_value(request)?;
    Ok(sha256_hex(canonical_json(&value)))
}

fn require_kind<'a>(registry: &'a EditRegistry, name: &str) -> Result<&'a Arc<dyn ContentKind>> {
    registry
        .kind(name)
        .ok_or_else(|| AppError::NotFound(UNKNOWN_KIND.into()))
}

fn push_unique(target: &mut Vec<String>, item: String) {
    if !target.contains(&item) {
        target.push(item);
    }
}

pub(super) async fn check_idempotency<T: Serialize>(
    unit: &mut Reading<'_>,
    id: &str,
    request: &T,
    reuse_message: &str,
) -> Result<(String, Option<Uncommitted>)> {
    let request_sha256 = request_digest(request)?;
    if let Some(existing) = store::find_edit_by_id(unit, id).await? {
        if existing.request_sha256 == request_sha256 {
            if let Some(outcome) = existing.outcome {
                return Ok((
                    request_sha256,
                    Some(Uncommitted {
                        outcome,
                        follow_ups: Vec::new(),
                    }),
                ));
            }
        }
        return Err(AppError::InvalidInput(reuse_message.into()));
    }
    Ok((request_sha256, None))
}

pub(super) async fn load_editable(
    unit: &mut Reading<'_>,
    registry: &EditRegistry,
    content: &ContentRef,
    require_editable: bool,
) -> Result<(Arc<dyn ContentKind>, Loaded, String)> {
    let kind = require_kind(registry, &content.kind)?;
    let loaded = kind
        .load(unit, &content.key)
        .await?
        .ok_or_else(|| AppError::NotFound(MISSING_ENTITY.into()))?;
    if require_editable {
        if let Editability::NotNow { reason } = &loaded.editability {
            return Err(AppError::InvalidState(reason.clone()));
        }
    }
    let revision = revision_of(&loaded.document);
    Ok((Arc::clone(kind), loaded, revision))
}

pub(super) struct StepContext<'a> {
    pub(super) registry: &'a EditRegistry,
    pub(super) kind: &'a Arc<dyn ContentKind>,
    pub(super) app_version: &'a str,
    pub(super) content: &'a ContentRef,
    pub(super) loaded: &'a Loaded,
}

pub(super) struct StepState {
    pub(super) doc: Value,
    pub(super) rev: String,
    pub(super) next_seq: i64,
    pub(super) affected: Vec<String>,
    pub(super) consequences: Vec<Consequence>,
    pub(super) follow_ups: Vec<(String, Value)>,
}

impl StepState {
    pub(super) fn new(doc: Value, rev: String, next_seq: i64, kind: &Arc<dyn ContentKind>) -> Self {
        let mut affected = Vec::new();
        for &name in kind.affects() {
            push_unique(&mut affected, name.to_owned());
        }
        Self {
            doc,
            rev,
            next_seq,
            affected,
            consequences: Vec::new(),
            follow_ups: Vec::new(),
        }
    }
}

pub(super) struct WriteStep<'a> {
    pub(super) new_edit_id: &'a str,
    pub(super) origin: &'a EditOrigin,
    pub(super) target: Option<&'a ContentAddress>,
    pub(super) context: Option<&'a Value>,
    pub(super) ops: &'a [EditOp],
    pub(super) inverse: &'a [EditOp],
    pub(super) after: Value,
    pub(super) reverts_edit_id: Option<&'a str>,
    pub(super) request_sha256: &'a str,
    pub(super) reverted_receipts: Option<&'a HashMap<String, Value>>,
    pub(super) saving: bool,
}

pub(super) async fn write_step(
    tx: &mut WriteTx,
    ctx: &StepContext<'_>,
    state: &mut StepState,
    step: WriteStep<'_>,
) -> Result<()> {
    let mut problems = form_problems(&ctx.loaded.form, &step.after);
    problems.extend(
        ctx.kind
            .check(&mut tx.reading(), &ctx.content.key, &state.doc, &step.after)
            .await?,
    );
    if let Some(first) = problems.into_iter().next() {
        return Err(AppError::InvalidInput(first.message));
    }

    let after_revision = revision_of(&step.after);
    let at = now_ms();
    let change = Change {
        edit_id: step.new_edit_id,
        content: ctx.content,
        scope: &ctx.loaded.scope,
        origin: step.origin,
        target: step.target,
        context: step.context,
        ops: step.ops,
        before: &state.doc,
        after: &step.after,
        reverted_receipt: None,
        at,
    };

    ctx.kind.store(tx, &change).await?;
    let (verb, noun) = if step.saving {
        ("saving", "saved edit")
    } else {
        ("reverting", "reverted edit")
    };
    let reloaded = ctx
        .kind
        .load(&mut tx.reading(), &ctx.content.key)
        .await?
        .ok_or_else(|| AppError::InvalidState(format!("Content disappeared while {verb}.")))?;
    if reloaded.document != step.after {
        return Err(AppError::InvalidState(format!(
            "The stored content does not match the {noun}."
        )));
    }

    let new_row = NewEditRow {
        id: step.new_edit_id,
        content: ctx.content,
        scope_feature: &ctx.loaded.scope.feature,
        scope_container: &ctx.loaded.scope.container,
        seq: state.next_seq,
        origin: step.origin,
        target: step.target,
        ops: step.ops,
        inverse: step.inverse,
        before_revision: &state.rev,
        after_revision: &after_revision,
        reverts_edit_id: step.reverts_edit_id,
        request_sha256: step.request_sha256,
        app_version: ctx.app_version,
        created_at: at,
    };
    store::insert_edit(tx, &new_row).await?;
    state.next_seq += 1;

    for reactor in ctx.registry.reactors_for(&ctx.content.kind) {
        let reactor_change = Change {
            edit_id: step.new_edit_id,
            content: ctx.content,
            scope: &ctx.loaded.scope,
            origin: step.origin,
            target: step.target,
            context: step.context,
            ops: step.ops,
            before: &state.doc,
            after: &step.after,
            reverted_receipt: step
                .reverted_receipts
                .and_then(|map| map.get(reactor.name())),
            at,
        };
        let reaction = reactor.apply(tx, &reactor_change).await?;
        if let Some(receipt) = reaction.receipt.as_ref() {
            store::insert_receipt(tx, step.new_edit_id, reactor.name(), receipt).await?;
        }
        for name in reaction.affected {
            push_unique(&mut state.affected, name);
        }
        state.consequences.extend(reaction.consequences);
        if let Some(follow_up) = reaction.follow_up {
            state
                .follow_ups
                .push((reactor.name().to_owned(), follow_up));
        }
    }

    state.doc = step.after;
    state.rev = after_revision;
    Ok(())
}

pub(super) async fn open_in(
    unit: &mut Reading<'_>,
    registry: &EditRegistry,
    content: &ContentRef,
) -> Result<EditableContent> {
    let (kind, loaded, revision) = load_editable(unit, registry, content, false).await?;
    let compatible = kind.compatible_revisions(&loaded.document);
    let edited_paths = history::edited_paths_at(unit, content, &revision, &compatible).await?;
    Ok(EditableContent {
        content: content.clone(),
        label: loaded.label,
        scope: loaded.scope,
        editable: loaded.editability,
        form: loaded.form,
        document: loaded.document,
        revision,
        notes: loaded.notes,
        edited_paths,
    })
}

pub(super) async fn preview(
    unit: &mut Reading<'_>,
    registry: &EditRegistry,
    request: &ContentEditRequest,
) -> Result<ContentEditPreview> {
    let (kind, loaded, current_revision) =
        load_editable(unit, registry, &request.content, true).await?;
    if current_revision != request.expected_revision {
        return Ok(ContentEditPreview {
            current: false,
            changed: false,
            problems: Vec::new(),
            notices: Vec::new(),
            consequences: Vec::new(),
        });
    }

    let (after, mut problems) = apply_ops_preview(&loaded.document, &loaded.form, &request.ops);
    let ops_ok = problems.is_empty();
    let changed = after != loaded.document;
    problems.extend(form_problems(&loaded.form, &after));
    if ops_ok {
        problems.extend(
            kind.check(unit, &request.content.key, &loaded.document, &after)
                .await?,
        );
    }
    let notices = apply::collect_notices(&loaded.form, &after);

    let mut consequences = Vec::new();
    if changed && problems.is_empty() {
        let origin = EditOrigin::from(request.source.clone());
        let change = Change {
            edit_id: &request.edit_id,
            content: &request.content,
            scope: &loaded.scope,
            origin: &origin,
            target: request.target.as_ref(),
            context: None,
            ops: &request.ops,
            before: &loaded.document,
            after: &after,
            reverted_receipt: None,
            at: now_ms(),
        };
        for reactor in registry.reactors_for(&request.content.kind) {
            consequences.extend(reactor.preview(unit, &change).await?);
        }
    }

    Ok(ContentEditPreview {
        current: true,
        changed,
        problems,
        notices,
        consequences,
    })
}

pub(super) async fn run_after_commit(registry: &EditRegistry, follow_ups: &[(String, Value)]) {
    for (reactor_name, value) in follow_ups {
        if let Some(reactor) = registry.reactor(reactor_name) {
            if let Err(err) = reactor.after_commit(value).await {
                tracing::warn!(
                    reactor = %reactor_name,
                    error = %err,
                    "edit reactor after_commit follow-up failed"
                );
            }
        }
    }
}
