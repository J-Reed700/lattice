//! Fitting a request to the model's context window, choosing its schema,
//! and building follow-ups when a reply is cut off or refused.

use std::collections::HashSet;

use super::super::request::GroundedRequest;
use super::super::shape::{FieldError, Held, Schema, Shape};
use super::super::shown::{Scope, Showing};
use super::diagnostics::NOT_READ;
pub(super) use super::schema_validation::describe_schema_mismatches;
use super::schema_validation::MAX_REPORTED_ISSUES;
use super::{Answered, Followup, Says, Sent};
use crate::application::ports::llm_port::LLMPort;
use crate::application::services::grounded_generation::{self, CallOptions};
use crate::shared::error::Result;
use serde_json::Value;

/// Enum arrays longer than this (such as large pointer-handle lists that are
/// already shown inline in the prompt) are elided in the schema reminder so
/// structural keys and nesting stay clear.
const MAX_SCHEMA_REMINDER_ENUM: usize = 12;

/// The one place a request is built from what a contract says.
fn request_of(says: Says, schema: Option<Schema>, call: &CallOptions) -> GroundedRequest {
    let mut request = GroundedRequest::of(says.instructions, says.task);
    request.evidence_heading = says.evidence_heading;
    request.evidence = says.evidence;
    request.selection = says.selection;
    request.closing = says.closing;
    request.history = says.history;
    request.output_tokens = says.output_tokens;
    request.output_fills_window = says.output_fills_window;
    request.schema = schema;
    request.call = call.clone();
    request
}

/// The schema the backend holds the model to (`request`), paired with the
/// strict enum-enforcing schema used locally to diagnose invalid replies (`validate`).
struct Schemas {
    request: Option<Schema>,
    validate: Option<Schema>,
}

fn schema_for<C: Answered>(llm: &dyn LLMPort, showing: &Showing<'_>) -> Schemas {
    let Some(counts) = <C::Answer as Shape>::schema(showing, Held::Counts) else {
        return Schemas {
            request: None,
            validate: None,
        };
    };
    if llm.enforces(&counts) {
        return Schemas {
            request: Some(counts.clone()),
            validate: Some(counts),
        };
    }
    let enums = <C::Answer as Shape>::schema(showing, Held::Enums);
    if let Some(enums_schema) = enums.as_ref() {
        if enums_schema != &counts && llm.enforces(enums_schema) {
            return Schemas {
                request: enums.clone(),
                validate: enums,
            };
        }
    }
    Schemas {
        request: <C::Answer as Shape>::schema(showing, Held::Plain),
        validate: enums.or(Some(counts)),
    }
}

/// What `input` shows on a fresh request of `scope`, and the request that says it.
pub(super) fn render<'s, C: Answered>(
    llm: &dyn LLMPort,
    scope: &'s mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<(Showing<'s>, GroundedRequest)> {
    let (showing, request, _) = render_validated::<C>(llm, scope, input, call)?;
    Ok((showing, request))
}

/// What `input` shows on a fresh request of `scope`, the request that says it,
/// and the strict local schema used to validate replies even when the backend
/// falls back to [`Held::Plain`].
pub(super) fn render_validated<'s, C: Answered>(
    llm: &dyn LLMPort,
    scope: &'s mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<(Showing<'s>, GroundedRequest, Option<Schema>)> {
    let mut showing = scope.request();
    let says = C::says(input, &mut showing)?;
    let schemas = schema_for::<C>(llm, &showing);
    Ok((
        showing,
        request_of(says, schemas.request, call),
        schemas.validate,
    ))
}

/// The tokens the request for `input` leaves for material, by the planner's
/// estimate: for a feature that sizes a search before it asks. Zero when the
/// request itself does not fit.
pub fn room<C: Answered>(llm: &dyn LLMPort, input: &C::Input, call: &CallOptions) -> Result<usize> {
    let mut scope = Scope::for_question();
    let (_, request) = render::<C>(llm, &mut scope, input, call)?;
    Ok(grounded_generation::evidence_room(llm, &at_its_largest(&request)).unwrap_or(0))
}

/// `request` as its largest follow-up sends it: the larger send of
/// [`larger_if_room`], whose doubled reservation also covers the correction,
/// which carries the answer. Material is sized and measured against this.
fn at_its_largest(request: &GroundedRequest) -> GroundedRequest {
    request.larger(2)
}

/// `input` cut to the material its request holds, by the backend's own count
/// where it has one. `None` when the contract packs nothing.
pub(super) async fn fitted<C: Answered>(
    llm: &dyn LLMPort,
    scope: &mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<Option<C::Input>> {
    let Some(bare) = C::within(input, 0) else {
        return Ok(None);
    };
    let (_, skeleton) = render::<C>(llm, scope, &bare, call)?;
    let skeleton = at_its_largest(&skeleton);
    let beside = match grounded_generation::estimate(llm, &skeleton) {
        Ok(measured) if measured.estimated < measured.allowed => measured.estimated,
        _ => return Ok(Some(bare)),
    };
    let first = grounded_generation::evidence_room(llm, &skeleton).unwrap_or(0);
    let mut room = first;
    while room > 0 {
        let Some(cut) = C::within(input, room) else {
            break;
        };
        let (_, request) = render::<C>(llm, scope, &cut, call)?;
        room = match grounded_generation::measure(llm, &at_its_largest(&request)).await {
            Ok(measured) if measured.fits() => {
                if room < first {
                    tracing::info!(
                        contract = C::ID.as_str(),
                        room = first,
                        shrunk_to = room,
                        exact = measured.exact,
                        "model_contract.fit"
                    );
                }
                return Ok(Some(cut));
            }
            Ok(measured) => grounded_generation::shrunk(room, beside, &measured),
            Err(_) => room / 2,
        };
    }
    tracing::info!(
        contract = C::ID.as_str(),
        room = first,
        shrunk_to = 0,
        "model_contract.fit"
    );
    Ok(Some(bare))
}

/// Whether `request` fits the window. A request the planner refuses does not.
pub(in crate::application::services::model_contract) async fn fits(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> bool {
    grounded_generation::measure(llm, request)
        .await
        .is_ok_and(|measured| measured.fits())
}

/// The step `sent` answers with twice the output room, when the backend has the room
/// and the planner's cap leaves the doubled room larger than the room it had.
pub(super) async fn larger_if_room(llm: &dyn LLMPort, sent: &Sent) -> Option<Followup> {
    if sent.request.output_fills_window() {
        return None;
    }
    let larger = at_its_largest(&sent.request);
    let grows = matches!(
        (
            grounded_generation::output_room(llm, &larger),
            grounded_generation::output_room(llm, &sent.request),
        ),
        (Ok(doubled), Ok(had)) if doubled > had
    );
    (grows && fits(llm, &larger).await).then_some(Followup(larger))
}

/// Strips oversized `enum` arrays from a schema clone so a `NOT_READ` reminder
/// stays small while keeping every required property and wrapper object intact.
fn compact_schema_for_reminder(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Array(items)) = map.get("enum") {
                if items.len() > MAX_SCHEMA_REMINDER_ENUM {
                    map.remove("enum");
                }
            }
            for child in map.values_mut() {
                compact_schema_for_reminder(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                compact_schema_for_reminder(item);
            }
        }
        _ => {}
    }
}

fn merge_diagnostics(
    mut mismatches: Vec<String>,
    field_errors: &[FieldError],
    told: &str,
) -> Vec<String> {
    let mut existing_paths: HashSet<String> = mismatches
        .iter()
        .filter_map(|line| line.split(':').next())
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    for error in field_errors {
        if mismatches.len() >= MAX_REPORTED_ISSUES {
            break;
        }
        if !error.path.is_empty() && existing_paths.contains(&error.path) {
            continue;
        }
        if told.contains(&error.message) {
            continue;
        }
        if !error.path.is_empty() {
            existing_paths.insert(error.path.clone());
        }
        mismatches.push(error.format());
    }
    mismatches
}

/// Formats `told` with any structural or field-level mismatches found in `sent.text`
/// and, when `include_schema && told == NOT_READ`, the compacted JSON schema.
/// Context-window fitting is handled by [`correction_for`] via [`fits`], never
/// by a hardcoded byte cap.
fn not_read_correction(
    sent: &Sent,
    told: &str,
    mismatches: &[String],
    include_schema: bool,
) -> Option<String> {
    let is_not_read = told == NOT_READ;
    if (!is_not_read || !include_schema) && mismatches.is_empty() {
        return None;
    }
    let mut message = told.to_owned();
    if !mismatches.is_empty() {
        message.push_str("\nProblems with your previous answer:\n");
        for issue in mismatches {
            message.push_str("- ");
            message.push_str(issue);
            message.push('\n');
        }
        message.pop();
    }
    if include_schema && is_not_read {
        if let Some(schema) = sent.request.schema.as_ref() {
            let mut compact = schema.as_json().clone();
            compact_schema_for_reminder(&mut compact);
            if let Ok(rendered) = serde_json::to_string(&compact) {
                message.push_str("\nFollow this exact JSON schema:\n");
                message.push_str(&rendered);
            } else if mismatches.is_empty() {
                return None;
            }
        } else if mismatches.is_empty() {
            return None;
        }
    }
    Some(message)
}

/// The step that asks again after `sent`, quoting `told`; restated when the reply does not fit.
pub(super) async fn correction_for(
    llm: &dyn LLMPort,
    sent: &Sent,
    told: &str,
    validation_schema: Option<&Schema>,
    field_errors: &[FieldError],
) -> Option<Followup> {
    let schema_mismatches = validation_schema
        .or(sent.request.schema.as_ref())
        .map(|schema| describe_schema_mismatches(&sent.text, schema.as_json()))
        .unwrap_or_default();
    let mismatches = merge_diagnostics(schema_mismatches, field_errors, told);
    if !mismatches.is_empty() {
        let sample: Vec<&str> = mismatches.iter().take(5).map(String::as_str).collect();
        tracing::info!(
            target: "lattice::answers",
            total = mismatches.len(),
            issues = ?sample,
            "Contract reply failed schema diagnostics"
        );
    }
    if let Some(with_schema) = not_read_correction(sent, told, &mismatches, true) {
        let corrected = sent.request.corrected(&sent.text, &with_schema);
        if fits(llm, &corrected).await {
            return Some(Followup(corrected));
        }
        let restated = sent.request.restated(&with_schema);
        if fits(llm, &restated).await {
            return Some(Followup(restated));
        }
    }
    if let Some(with_mismatches) = not_read_correction(sent, told, &mismatches, false) {
        let corrected = sent.request.corrected(&sent.text, &with_mismatches);
        if fits(llm, &corrected).await {
            return Some(Followup(corrected));
        }
        let restated = sent.request.restated(&with_mismatches);
        if fits(llm, &restated).await {
            return Some(Followup(restated));
        }
    }
    let corrected = sent.request.corrected(&sent.text, told);
    if fits(llm, &corrected).await {
        return Some(Followup(corrected));
    }
    let restated = sent.request.restated(told);
    fits(llm, &restated).await.then_some(Followup(restated))
}
