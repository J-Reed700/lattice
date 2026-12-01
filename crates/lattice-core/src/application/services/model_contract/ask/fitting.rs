//! Fitting a request to the model's context window, choosing its schema,
//! and building follow-ups when a reply is cut off or refused.

use super::super::request::GroundedRequest;
use super::super::shape::{Held, Schema, Shape};
use super::super::shown::{Scope, Showing};
use super::diagnostics::NOT_READ;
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

/// The schema the backend holds the model to: with the lengths the request sets, else with enumerated
/// pointers, else with plain ones.
fn schema_for<C: Answered>(llm: &dyn LLMPort, showing: &Showing<'_>) -> Option<Schema> {
    let counts = <C::Answer as Shape>::schema(showing, Held::Counts)?;
    if llm.enforces(&counts) {
        return Some(counts);
    }
    let enums = <C::Answer as Shape>::schema(showing, Held::Enums)?;
    if enums != counts && llm.enforces(&enums) {
        return Some(enums);
    }
    <C::Answer as Shape>::schema(showing, Held::Plain)
}

/// What `input` shows on a fresh request of `scope`, and the request that says it.
pub(super) fn render<'s, C: Answered>(
    llm: &dyn LLMPort,
    scope: &'s mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<(Showing<'s>, GroundedRequest)> {
    let mut showing = scope.request();
    let says = C::says(input, &mut showing)?;
    let schema = schema_for::<C>(llm, &showing);
    Ok((showing, request_of(says, schema, call)))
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

/// Attempts to parse JSON from a model reply (stripping optional markdown
/// fences) so `NOT_READ` retries can pinpoint missing or misplaced fields.
fn parse_json_for_diagnosis(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    let without_fence = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map(str::trim)?;
    serde_json::from_str::<Value>(without_fence).ok()
}

fn value_matches_schema_type(value: &Value, expected: &str) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => "integer",
        Value::Number(_) => "number",
        Value::Null => "null",
    }
}

fn format_enum_sample(allowed: &[Value]) -> String {
    if allowed.len() <= 8 {
        return allowed
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(", ");
    }
    let head = allowed
        .iter()
        .take(3)
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let tail = allowed.last().map(Value::to_string).unwrap_or_default();
    format!("{head}, ... ({} allowed), {tail}", allowed.len())
}

fn collect_schema_mismatches(
    value: &Value,
    schema: &Value,
    path: &str,
    mismatches: &mut Vec<String>,
) {
    let Some(schema_obj) = schema.as_object() else {
        return;
    };
    if let Some(branches) = schema_obj
        .get("oneOf")
        .or_else(|| schema_obj.get("anyOf"))
        .and_then(Value::as_array)
    {
        let mut branch_probes: Vec<(Vec<String>, Option<String>)> =
            Vec::with_capacity(branches.len());
        for branch in branches {
            let mut probe = Vec::new();
            collect_schema_mismatches(value, branch, path, &mut probe);
            if probe.is_empty() {
                return;
            }
            let kind = branch
                .get("properties")
                .and_then(|props| props.get("kind"))
                .and_then(|kind| kind.get("enum"))
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_str)
                .map(str::to_owned);
            branch_probes.push((probe, kind));
        }
        let value_kind = value
            .as_object()
            .and_then(|object| object.get("kind"))
            .and_then(Value::as_str);
        if let Some(value_kind) = value_kind {
            if let Some((probe, _)) = branch_probes
                .iter()
                .find(|(_, branch_kind)| branch_kind.as_deref() == Some(value_kind))
            {
                mismatches.extend(probe.iter().cloned());
                return;
            }
        }
        let allowed_kinds: Vec<&str> = branch_probes
            .iter()
            .filter_map(|(_, kind)| kind.as_deref())
            .collect();
        if !allowed_kinds.is_empty() {
            mismatches.push(format!(
                "{path}: does not match any allowed schema variant (allowed kind: {})",
                allowed_kinds.join(", ")
            ));
        } else {
            mismatches.push(format!("{path}: does not match any allowed schema variant"));
        }
        if let Some((closest, _)) = branch_probes.iter().min_by_key(|(probe, _)| probe.len()) {
            mismatches.extend(closest.iter().cloned());
        }
        return;
    }
    if let Some(expected_type) = schema_obj.get("type") {
        let type_ok = match expected_type {
            Value::String(ty) => value_matches_schema_type(value, ty),
            Value::Array(types) => types
                .iter()
                .filter_map(Value::as_str)
                .any(|ty| value_matches_schema_type(value, ty)),
            _ => true,
        };
        if !type_ok {
            mismatches.push(format!(
                "{path}: expected {expected_type}, got {}",
                json_type_name(value)
            ));
            return;
        }
    }
    if let Some(allowed) = schema_obj.get("enum").and_then(Value::as_array) {
        if !allowed.iter().any(|candidate| candidate == value) {
            mismatches.push(format!(
                "{path}: value {value} is not in allowed enum [{}]",
                format_enum_sample(allowed)
            ));
            return;
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            let missing: Vec<&str> = required
                .iter()
                .filter_map(Value::as_str)
                .filter(|key| !object.contains_key(*key))
                .collect();
            if !missing.is_empty() {
                mismatches.push(format!(
                    "{path}: missing required field(s): {}",
                    missing.join(", ")
                ));
            }
        }
        let properties = schema_obj.get("properties").and_then(Value::as_object);
        if schema_obj
            .get("additionalProperties")
            .and_then(Value::as_bool)
            == Some(false)
        {
            if let Some(props) = properties {
                let unexpected: Vec<&str> = object
                    .keys()
                    .map(String::as_str)
                    .filter(|key| !props.contains_key(*key))
                    .collect();
                if !unexpected.is_empty() {
                    mismatches.push(format!(
                        "{path}: unexpected field(s): {}",
                        unexpected.join(", ")
                    ));
                }
            }
        }
        if let Some(props) = properties {
            for (key, prop_schema) in props {
                if let Some(child) = object.get(key) {
                    let child_path = if path == "root" {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    collect_schema_mismatches(child, prop_schema, &child_path, mismatches);
                }
            }
        }
    } else if let Some(array) = value.as_array() {
        if let Some(min_items) = schema_obj.get("minItems").and_then(Value::as_u64) {
            if (array.len() as u64) < min_items {
                mismatches.push(format!(
                    "{path}: has {} item(s), expected at least {min_items}",
                    array.len()
                ));
            }
        }
        if let Some(max_items) = schema_obj.get("maxItems").and_then(Value::as_u64) {
            if (array.len() as u64) > max_items {
                mismatches.push(format!(
                    "{path}: has {} item(s), expected at most {max_items}",
                    array.len()
                ));
            }
        }
        if let Some(item_schema) = schema_obj.get("items") {
            for (index, item) in array.iter().enumerate() {
                collect_schema_mismatches(
                    item,
                    item_schema,
                    &format!("{path}[{index}]"),
                    mismatches,
                );
            }
        }
    }
}

/// Diffs a JSON reply against `schema` so a `NOT_READ` retry can name the
/// exact missing, unexpected, or mistyped fields.
pub(super) fn describe_schema_mismatches(text: &str, schema: &Value) -> Vec<String> {
    let Some(value) = parse_json_for_diagnosis(text) else {
        return Vec::new();
    };
    let mut mismatches = Vec::new();
    collect_schema_mismatches(&value, schema, "root", &mut mismatches);
    mismatches
}

/// Formats `told` with any structural mismatches found in `sent.text` and,
/// when `include_schema && told == NOT_READ`, the compacted JSON schema.
/// Context-window fitting is handled by [`correction_for`] via [`fits`], never
/// by a hardcoded byte cap.
fn not_read_correction(
    sent: &Sent,
    told: &str,
    mismatches: &[String],
    include_schema: bool,
) -> Option<String> {
    let is_not_read = told == NOT_READ;
    if !is_not_read && mismatches.is_empty() {
        return None;
    }
    let schema = sent.request.schema.as_ref()?;
    if !(include_schema && is_not_read) && mismatches.is_empty() {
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
        let mut compact = schema.as_json().clone();
        compact_schema_for_reminder(&mut compact);
        if let Ok(rendered) = serde_json::to_string(&compact) {
            message.push_str("\nFollow this exact JSON schema:\n");
            message.push_str(&rendered);
        } else if mismatches.is_empty() {
            return None;
        }
    }
    Some(message)
}

/// The step that asks again after `sent`, quoting `told`; restated when the reply does not fit.
pub(super) async fn correction_for(llm: &dyn LLMPort, sent: &Sent, told: &str) -> Option<Followup> {
    let mismatches = sent
        .request
        .schema
        .as_ref()
        .map(|schema| describe_schema_mismatches(&sent.text, schema.as_json()))
        .unwrap_or_default();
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
