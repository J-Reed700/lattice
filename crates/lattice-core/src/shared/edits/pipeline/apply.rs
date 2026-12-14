//! Applying validated content edits and extracting field paths and notices.

use serde_json::Value;

use super::super::notices::markdown_notices;
use super::super::ops::apply_ops;
use super::super::registry::EditRegistry;
use super::super::store;
use super::super::types::{
    ContentEditOutcome, ContentEditRequest, EditOp, EditOrigin, FieldNotice, FieldSpec, TextFormat,
    Uncommitted,
};
use super::{
    check_idempotency, load_editable, push_unique, write_step, StepContext, StepState, WriteStep,
    CONFLICT_MESSAGE,
};
use crate::shared::error::{AppError, Result};
use crate::shared::persistence::WriteTx;

fn list_path_of(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or(path)
        .to_owned()
}

pub(super) fn extract_paths(ops: &[EditOp], inverse: &[EditOp]) -> Vec<String> {
    let mut paths = Vec::new();
    for (op, inv) in ops.iter().zip(inverse.iter().rev()) {
        let path = match (op, inv) {
            (EditOp::Replace { path, .. }, _) => path.clone(),
            (EditOp::Add { path, .. }, EditOp::Remove { path: actual_path }) => {
                let _ = path;
                actual_path.clone()
            }
            (EditOp::Add { path, .. }, _) | (EditOp::Remove { path }, _) => path.clone(),
        };
        push_unique(&mut paths, path);
    }
    paths
}

pub(super) fn extract_edited_field_paths(ops: &[EditOp]) -> Vec<String> {
    let mut paths = Vec::new();
    for op in ops {
        let path = match op {
            EditOp::Replace { path, .. } => path.clone(),
            EditOp::Add { path, .. } | EditOp::Remove { path } => list_path_of(path),
        };
        push_unique(&mut paths, path);
    }
    paths
}

pub(super) fn collect_notices(form: &[FieldSpec], document: &Value) -> Vec<FieldNotice> {
    let mut notices = Vec::new();
    let Some(obj) = document.as_object() else {
        return notices;
    };
    for spec in form {
        match spec {
            FieldSpec::Text {
                path,
                format: TextFormat::Markdown,
                ..
            } => {
                if let Some(text) = path
                    .strip_prefix('/')
                    .and_then(|key| obj.get(key))
                    .and_then(Value::as_str)
                {
                    notices.extend(markdown_notices(path, text));
                }
            }
            FieldSpec::List { path, item, .. } => {
                let Some(members) = path
                    .strip_prefix('/')
                    .and_then(|key| obj.get(key))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for (index, member) in members.iter().enumerate() {
                    let Some(member_obj) = member.as_object() else {
                        continue;
                    };
                    for item_spec in item {
                        if let FieldSpec::Text {
                            path: item_path,
                            format: TextFormat::Markdown,
                            ..
                        } = item_spec
                        {
                            if let Some(text) = item_path
                                .strip_prefix('/')
                                .and_then(|key| member_obj.get(key))
                                .and_then(Value::as_str)
                            {
                                let full_path = format!("{path}/{index}{item_path}");
                                notices.extend(markdown_notices(&full_path, text));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    notices
}

pub(in crate::shared::edits) async fn apply_in(
    tx: &mut WriteTx,
    registry: &EditRegistry,
    app_version: &str,
    request: &ContentEditRequest,
    context: Option<&Value>,
) -> Result<Uncommitted> {
    let (request_sha256, replay) = check_idempotency(
        &mut tx.reading(),
        &request.edit_id,
        request,
        "This edit id was already used for another request.",
    )
    .await?;
    if let Some(uncommitted) = replay {
        return Ok(uncommitted);
    }

    let (kind, loaded, before_revision) =
        load_editable(&mut tx.reading(), registry, &request.content, true).await?;
    if before_revision != request.expected_revision {
        return Err(AppError::Conflict(CONFLICT_MESSAGE.into()));
    }

    let (after, inverse) = apply_ops(&loaded.document, &loaded.form, &request.ops)?;
    if after == loaded.document {
        return Ok(Uncommitted {
            outcome: ContentEditOutcome {
                edit_id: request.edit_id.clone(),
                changed: false,
                content: request.content.clone(),
                scope: loaded.scope,
                revision: before_revision,
                affected: Vec::new(),
                consequences: Vec::new(),
                reverted: Vec::new(),
            },
            follow_ups: Vec::new(),
        });
    }

    let existing_rows = store::load_entity_edits(&mut tx.reading(), &request.content).await?;
    let next_seq = existing_rows.last().map_or(1, |row| row.seq + 1);
    let compatible = kind.compatible_revisions(&loaded.document);
    let chain_before =
        super::revert::chain_before_revision(&existing_rows, &before_revision, &compatible);
    let origin = EditOrigin::from(request.source.clone());
    let mut state = StepState::new(loaded.document.clone(), chain_before, next_seq, &kind);
    let ctx = StepContext {
        registry,
        kind: &kind,
        app_version,
        content: &request.content,
        loaded: &loaded,
    };
    write_step(
        tx,
        &ctx,
        &mut state,
        WriteStep {
            new_edit_id: &request.edit_id,
            origin: &origin,
            target: request.target.as_ref(),
            context,
            ops: &request.ops,
            inverse: &inverse,
            after,
            reverts_edit_id: None,
            request_sha256: &request_sha256,
            reverted_receipts: None,
            saving: true,
        },
    )
    .await?;

    let outcome = ContentEditOutcome {
        edit_id: request.edit_id.clone(),
        changed: true,
        content: request.content.clone(),
        scope: loaded.scope,
        revision: state.rev,
        affected: state.affected,
        consequences: state.consequences,
        reverted: Vec::new(),
    };
    store::set_outcome(tx, &request.edit_id, &outcome).await?;
    Ok(Uncommitted {
        outcome,
        follow_ups: state.follow_ups,
    })
}
