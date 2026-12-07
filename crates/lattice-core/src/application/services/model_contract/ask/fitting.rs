//! Fitting a request to the model's context window, choosing its schema,
//! and building follow-ups when a reply is cut off or refused.

use std::collections::HashSet;

use super::super::request::GroundedRequest;
use super::super::shape::{
    compact_schema_for_prompt, FieldError, FieldErrorKind, Held, Schema, Shape,
};
use super::super::shown::{Scope, Showing};
use super::diagnostics::Correction;
#[cfg(test)]
pub(super) use super::schema_validation::describe_schema_mismatches;
use super::schema_validation::{CompiledSchema, MAX_REPORTED_ISSUES};
use super::{Answered, Followup, Says, Sent};
use crate::application::ports::llm_port::LLMPort;
use crate::application::services::grounded_generation::{self, CallOptions};
use crate::shared::error::{AppError, Result};
use crate::shared::text::group_digits;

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
/// strict enum-enforcing compiled validator used locally to diagnose invalid replies (`validate`).
struct Schemas {
    request: Option<Schema>,
    validate: Option<CompiledSchema>,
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
            validate: Some(CompiledSchema::compile(counts)),
        };
    }
    let enums = <C::Answer as Shape>::schema(showing, Held::Enums);
    if let Some(enums_schema) = enums.as_ref() {
        if enums_schema != &counts && llm.enforces(enums_schema) {
            return Schemas {
                request: enums.clone(),
                validate: enums.map(CompiledSchema::compile),
            };
        }
    }
    Schemas {
        request: <C::Answer as Shape>::schema(showing, Held::Plain),
        validate: enums.or(Some(counts)).map(CompiledSchema::compile),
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
/// and the strict compiled local validator used to diagnose replies even when
/// the backend falls back to [`Held::Plain`].
pub(super) fn render_validated<'s, C: Answered>(
    llm: &dyn LLMPort,
    scope: &'s mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<(Showing<'s>, GroundedRequest, Option<CompiledSchema>)> {
    let mut showing = scope.request();
    let says = C::says(input, &mut showing)?;
    let schemas = schema_for::<C>(llm, &showing);
    Ok((
        showing,
        request_of(says, schemas.request, call),
        schemas.validate,
    ))
}

/// The request for `bare`, an input that carries none of its material, as
/// its largest follow-up sends it: what material is sized and measured against.
fn skeleton<C: Answered>(
    llm: &dyn LLMPort,
    scope: &mut Scope,
    bare: &C::Input,
    call: &CallOptions,
) -> Result<GroundedRequest> {
    let (_, request) = render::<C>(llm, scope, bare, call)?;
    Ok(at_its_largest(&request))
}

/// The tokens `skeleton` leaves for material, by the planner's estimate. Zero
/// when the request itself does not fit. The one meter of every decision about
/// the room: [`room`], [`leaves_least_room`] and [`fitted`] read it alike.
fn room_beside(llm: &dyn LLMPort, skeleton: &GroundedRequest) -> usize {
    grounded_generation::evidence_room(llm, skeleton).unwrap_or(0)
}

/// The tokens the request for `input` leaves for material, by the planner's
/// estimate: for a feature that sizes a search before it asks. Zero when the
/// request itself does not fit.
pub fn room<C: Answered>(llm: &dyn LLMPort, input: &C::Input, call: &CallOptions) -> Result<usize> {
    let skeleton = skeleton::<C>(llm, &mut Scope::for_question(), input, call)?;
    Ok(room_beside(llm, &skeleton))
}

/// Whether the request for `input` leaves the room `C` requires for its
/// material ([`Answered::least_room`]), as [`fitted`] decides it first: for a
/// feature that must know before it plans other material. A contract that
/// packs nothing requires none.
pub fn leaves_least_room<C: Answered>(
    llm: &dyn LLMPort,
    input: &C::Input,
    call: &CallOptions,
) -> Result<bool> {
    let Some(bare) = C::within(input, 0) else {
        return Ok(true);
    };
    let skeleton = skeleton::<C>(llm, &mut Scope::for_question(), &bare, call)?;
    Ok(Short::of(room_beside(llm, &skeleton), C::least_room(llm, input)).is_none())
}

/// What [`fitted`] finds for the material of a request. Each driver decides
/// what a [`Fit::Short`] means for its ask.
pub(super) enum Fit<I> {
    /// The contract packs no material: the input is asked as it is.
    Unpacked,
    /// The input cut to the material its request holds; none when the
    /// contract requires no room for it.
    Cut(I),
    /// The room is below what the contract requires: the request is not worth
    /// sending, and nothing was sent.
    Short(Short),
}

/// A room below the least a contract requires for its material
/// ([`Answered::least_room`]).
pub(super) struct Short {
    room: usize,
    least: usize,
}

impl Short {
    /// `room` when it is below `least`; `None` when it leaves enough.
    fn of(room: usize, least: usize) -> Option<Self> {
        (room < least).then_some(Self { room, least })
    }

    /// The refusal of an ask that sends nothing for want of room: what the
    /// window leaves and what is needed. The one place it is worded.
    pub(super) fn refusal(&self, llm: &dyn LLMPort) -> AppError {
        let window = group_digits(llm.max_context_tokens() as u64);
        let room = group_digits(self.room as u64);
        let least = group_digits(self.least as u64);
        AppError::WindowTooSmall(format!(
            "{}'s {window}-token context window leaves room for {room} tokens of the material this request needs, and it needs at least {least}",
            llm.model_name(),
        ))
    }
}

/// `bare`, the request without its material: sent only when the contract
/// requires no room for material, else short of it.
fn without_material<I>(bare: I, least: usize) -> Fit<I> {
    match Short::of(0, least) {
        Some(short) => Fit::Short(short),
        None => Fit::Cut(bare),
    }
}

/// `request` as its largest follow-up sends it: the larger send of
/// [`larger_if_room`], whose doubled reservation also covers the correction,
/// which carries the answer. Material is sized and measured against this.
fn at_its_largest(request: &GroundedRequest) -> GroundedRequest {
    request.larger(2)
}

/// `input` cut to the material its request holds, by the backend's own count
/// where it has one, or [`Fit::Short`], having sent nothing, when the room
/// found, by the estimate or after measuring, is below what
/// [`Answered::least_room`] requires. `Err` only when the request cannot be said.
pub(super) async fn fitted<C: Answered>(
    llm: &dyn LLMPort,
    scope: &mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<Fit<C::Input>> {
    let Some(bare) = C::within(input, 0) else {
        return Ok(Fit::Unpacked);
    };
    let least = C::least_room(llm, input);
    let skeleton = skeleton::<C>(llm, scope, &bare, call)?;
    let beside = match grounded_generation::estimate(llm, &skeleton) {
        Ok(measured) if measured.estimated < measured.allowed => measured.estimated,
        _ => return Ok(without_material(bare, least)),
    };
    let first = room_beside(llm, &skeleton);
    if let Some(short) = Short::of(first, least) {
        return Ok(Fit::Short(short));
    }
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
                return Ok(Fit::Cut(cut));
            }
            Ok(measured) => grounded_generation::shrunk(room, beside, &measured),
            Err(_) => room / 2,
        };
        if let Some(short) = Short::of(room, least) {
            return Ok(Fit::Short(short));
        }
    }
    tracing::info!(
        contract = C::ID.as_str(),
        room = first,
        shrunk_to = 0,
        "model_contract.fit"
    );
    Ok(without_material(bare, least))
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

/// Deduplicates schema and field-reader diagnostics on `(path, kind)`, keeping
/// schema errors first and skipping `Refused` when the correction lead already
/// states that refusal.
fn merge_diagnostics(
    schema_errors: Vec<FieldError>,
    field_errors: &[FieldError],
    skip_refused: bool,
) -> Vec<FieldError> {
    let mut seen: HashSet<(String, FieldErrorKind)> = HashSet::new();
    let mut merged = Vec::new();
    for error in schema_errors
        .into_iter()
        .chain(field_errors.iter().cloned())
    {
        if skip_refused && error.kind == FieldErrorKind::Refused {
            continue;
        }
        if !seen.insert((error.path.clone(), error.kind)) {
            continue;
        }
        if merged.len() >= MAX_REPORTED_ISSUES {
            break;
        }
        merged.push(error);
    }
    merged
}

/// Formats `correction.told` with any structural or field-level mismatches found in
/// `sent.text` and, when `include_schema && correction.restate_schema`, the
/// compacted JSON schema. Context-window fitting is handled by [`correction_for`]
/// via [`fits`], never by a hardcoded byte cap.
fn not_read_correction(
    sent: &Sent,
    correction: &Correction,
    mismatches: &[FieldError],
    include_schema: bool,
) -> Option<String> {
    if (!correction.restate_schema || !include_schema) && mismatches.is_empty() {
        return None;
    }
    let mut message = correction.told.clone();
    if !mismatches.is_empty() {
        message.push_str("\nProblems with your previous answer:\n");
        for issue in mismatches {
            message.push_str("- ");
            message.push_str(&issue.format());
            message.push('\n');
        }
        message.pop();
    }
    if include_schema && correction.restate_schema {
        if let Some(schema) = sent.request.schema.as_ref() {
            let mut compact = schema.as_json().clone();
            compact_schema_for_prompt(&mut compact);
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

/// The step that asks again after `sent`, quoting `correction.told`; restated
/// when the reply does not fit.
pub(super) async fn correction_for(
    llm: &dyn LLMPort,
    sent: &Sent,
    correction: &Correction,
    validation_schema: Option<&CompiledSchema>,
    field_errors: &[FieldError],
) -> Option<Followup> {
    let compiled_fallback;
    let validator = match validation_schema {
        Some(validator) => Some(validator),
        None => match sent.request.schema.as_ref() {
            Some(schema) => {
                compiled_fallback = CompiledSchema::compile(schema.clone());
                Some(&compiled_fallback)
            }
            None => None,
        },
    };
    let schema_errors = validator
        .map(|schema| schema.describe(&sent.text))
        .unwrap_or_default();
    let mismatches = merge_diagnostics(schema_errors, field_errors, correction.is_refusal);
    if !mismatches.is_empty() {
        let sample: Vec<String> = mismatches.iter().take(5).map(FieldError::format).collect();
        tracing::info!(
            target: "lattice::answers",
            total = mismatches.len(),
            issues = ?sample,
            "Contract reply failed schema diagnostics"
        );
    }
    if let Some(with_schema) = not_read_correction(sent, correction, &mismatches, true) {
        let corrected = sent.request.corrected(&sent.text, &with_schema);
        if fits(llm, &corrected).await {
            return Some(Followup(corrected));
        }
        let restated = sent.request.restated(&with_schema);
        if fits(llm, &restated).await {
            return Some(Followup(restated));
        }
    }
    if let Some(with_mismatches) = not_read_correction(sent, correction, &mismatches, false) {
        let corrected = sent.request.corrected(&sent.text, &with_mismatches);
        if fits(llm, &corrected).await {
            return Some(Followup(corrected));
        }
        let restated = sent.request.restated(&with_mismatches);
        if fits(llm, &restated).await {
            return Some(Followup(restated));
        }
    }
    let corrected = sent.request.corrected(&sent.text, &correction.told);
    if fits(llm, &corrected).await {
        return Some(Followup(corrected));
    }
    let restated = sent.request.restated(&correction.told);
    fits(llm, &restated).await.then_some(Followup(restated))
}
