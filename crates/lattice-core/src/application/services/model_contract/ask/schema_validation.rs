//! JSON Schema validation diagnostics for model contract retries.
//!
//! Uses [`jsonschema`] to report all structural, type, enum, length, and branch
//! mismatches with JSON paths so a single correction turn can fix every error.

use std::collections::HashSet;

use jsonschema::error::{TypeKind, ValidationErrorKind};
use jsonschema::paths::{JSONPointer, PathChunk};
use jsonschema::{JSONSchema, ValidationError};
use serde_json::Value;

use super::super::json_diag::type_mismatch;
use super::super::shape::{read_document_value, FieldError, FieldErrorKind, Schema};

/// Maximum number of mismatch lines included in a single retry prompt.
pub(super) const MAX_REPORTED_ISSUES: usize = 25;

/// Guard against infinite recursion on cyclic or deeply nested combinator schemas.
const MAX_COMBINATOR_DEPTH: usize = 8;

/// A schema together with its compiled validator (compiled once per request).
#[derive(Debug)]
pub(super) struct CompiledSchema {
    schema: Schema,
    compiled: Option<JSONSchema>,
}

impl CompiledSchema {
    pub(super) fn compile(schema: Schema) -> Self {
        let compiled = match JSONSchema::compile(schema.as_json()) {
            Ok(validator) => Some(validator),
            Err(error) => {
                tracing::warn!(%error, "Failed to compile JSON schema for contract diagnostics");
                None
            }
        };
        Self { schema, compiled }
    }

    pub(super) fn describe(&self, text: &str) -> Vec<FieldError> {
        let Some(value) = parse_json_for_diagnosis(text) else {
            let reason = match serde_json::from_str::<Value>(text.trim()) {
                Err(err) => format!("reply is not valid JSON ({err})"),
                Ok(_) => "reply is not a JSON object".to_owned(),
            };
            return vec![FieldError::new("root", FieldErrorKind::InvalidJson, reason)];
        };
        let mut raw_issues = Vec::new();
        if let Some(compiled) = &self.compiled {
            validate_with_compiled(
                &value,
                self.schema.as_json(),
                compiled,
                "",
                0,
                &mut raw_issues,
            );
        }
        dedupe_and_cap(raw_issues)
    }
}

/// Validates `text` against `schema`, returning path-qualified [`FieldError`]s.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn describe_schema_mismatches(text: &str, schema: &Value) -> Vec<FieldError> {
    CompiledSchema::compile(Schema::made(schema.clone())).describe(text)
}

/// Extracts the JSON object `document::read` located, or a root JSON array if
/// the text starts with `[` (for root-array schema checks).
fn parse_json_for_diagnosis(text: &str) -> Option<Value> {
    if let Some(object) = read_document_value(text) {
        return Some(object);
    }
    let trimmed = text.trim();
    if trimmed.starts_with('[') {
        if let Ok(value @ Value::Array(_)) = serde_json::from_str::<Value>(trimmed) {
            return Some(value);
        }
    }
    None
}

fn validate_against_schema(
    value: &Value,
    schema: &Value,
    base_path: &str,
    depth: usize,
    issues: &mut Vec<FieldError>,
) {
    let compiled = match JSONSchema::compile(schema) {
        Ok(compiled) => compiled,
        Err(error) => {
            tracing::warn!(%error, "Failed to compile JSON schema branch for contract diagnostics");
            return;
        }
    };
    validate_with_compiled(value, schema, &compiled, base_path, depth, issues);
}

fn validate_with_compiled(
    value: &Value,
    schema: &Value,
    compiled: &JSONSchema,
    base_path: &str,
    depth: usize,
    issues: &mut Vec<FieldError>,
) {
    let Err(errors) = compiled.validate(value) else {
        return;
    };
    for error in errors {
        let rel_path = join_instance_path(base_path, &error.instance_path);
        match &error.kind {
            ValidationErrorKind::Required { property } => {
                let name = property
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| property.to_string());
                let field_path = join_property_path(&rel_path, &name);
                issues.push(FieldError::new(
                    field_path,
                    FieldErrorKind::MissingField,
                    "missing required field",
                ));
            }
            ValidationErrorKind::AnyOf | ValidationErrorKind::OneOfNotValid => {
                collect_combinator_mismatches(&error, schema, &rel_path, depth, issues);
            }
            _ => {
                let path = display_path(&rel_path);
                let (kind, message) = format_validation_error(&error);
                issues.push(FieldError::new(path, kind, message));
            }
        }
    }
}

fn collect_combinator_mismatches(
    error: &ValidationError<'_>,
    schema: &Value,
    rel_path: &str,
    depth: usize,
    issues: &mut Vec<FieldError>,
) {
    let path = display_path(rel_path);
    if depth >= MAX_COMBINATOR_DEPTH {
        issues.push(FieldError::new(
            path,
            FieldErrorKind::Constraint,
            "does not match any allowed schema variant",
        ));
        return;
    }
    let Some(branches) = schema
        .pointer(&error.schema_path.to_string())
        .and_then(Value::as_array)
    else {
        issues.push(FieldError::new(
            path,
            FieldErrorKind::Constraint,
            "does not match any allowed schema variant",
        ));
        return;
    };

    let mut branch_probes: Vec<(Vec<FieldError>, Option<String>)> =
        Vec::with_capacity(branches.len());
    for branch in branches {
        let mut probe = Vec::new();
        validate_against_schema(&error.instance, branch, rel_path, depth + 1, &mut probe);
        if probe.is_empty() {
            return;
        }
        let kind = branch
            .pointer("/properties/kind/enum/0")
            .or_else(|| branch.pointer("/properties/kind/const"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        branch_probes.push((probe, kind));
    }

    let value_kind = error
        .instance
        .as_object()
        .and_then(|object| object.get("kind"))
        .and_then(Value::as_str);
    if let Some(value_kind) = value_kind {
        if let Some((probe, _)) = branch_probes
            .iter()
            .find(|(_, branch_kind)| branch_kind.as_deref() == Some(value_kind))
        {
            issues.extend(probe.iter().cloned());
            return;
        }
    }

    let allowed_kinds: Vec<&str> = branch_probes
        .iter()
        .filter_map(|(_, kind)| kind.as_deref())
        .collect();
    let msg = if !allowed_kinds.is_empty() {
        format!(
            "does not match any allowed schema variant (allowed kind: {})",
            allowed_kinds.join(", ")
        )
    } else {
        "does not match any allowed schema variant".to_owned()
    };
    issues.push(FieldError::new(path, FieldErrorKind::Constraint, msg));
    if let Some((closest, _)) = branch_probes.iter().min_by_key(|(probe, _)| probe.len()) {
        issues.extend(closest.iter().cloned());
    }
}

fn format_validation_error(error: &ValidationError<'_>) -> (FieldErrorKind, String) {
    match &error.kind {
        ValidationErrorKind::AdditionalProperties { unexpected }
        | ValidationErrorKind::UnevaluatedProperties { unexpected } => (
            FieldErrorKind::UnexpectedField,
            format!("unexpected field(s): {}", unexpected.join(", ")),
        ),
        ValidationErrorKind::Type {
            kind: TypeKind::Single(expected),
        } => (
            FieldErrorKind::TypeMismatch,
            type_mismatch(&expected.to_string(), &error.instance),
        ),
        ValidationErrorKind::Type {
            kind: TypeKind::Multiple(expected),
        } => {
            let names: Vec<String> = (*expected)
                .into_iter()
                .map(|ty| format!("\"{ty}\""))
                .collect();
            (
                FieldErrorKind::TypeMismatch,
                format!(
                    "expected one of [{}], got {}",
                    names.join(", "),
                    super::super::json_diag::json_type_name(&error.instance)
                ),
            )
        }
        ValidationErrorKind::Enum { options } => {
            let msg = if let Some(allowed) = options.as_array() {
                format!(
                    "value {} is not in allowed enum [{}]",
                    short_value(&error.instance),
                    format_enum_sample(allowed)
                )
            } else {
                format!("value {} is not allowed", short_value(&error.instance))
            };
            (FieldErrorKind::InvalidEnum, msg)
        }
        ValidationErrorKind::Constant { expected_value } => (
            FieldErrorKind::InvalidEnum,
            format!(
                "expected {}, got {}",
                short_value(expected_value),
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::MinItems { limit } => {
            let count = error.instance.as_array().map_or(0, Vec::len);
            (
                FieldErrorKind::ArrayLength,
                format!("has {count} item(s), expected at least {limit}"),
            )
        }
        ValidationErrorKind::MaxItems { limit } => {
            let count = error.instance.as_array().map_or(0, Vec::len);
            (
                FieldErrorKind::ArrayLength,
                format!("has {count} item(s), expected at most {limit}"),
            )
        }
        ValidationErrorKind::AdditionalItems { limit } => (
            FieldErrorKind::ArrayLength,
            format!("contains more than {limit} item(s)"),
        ),
        ValidationErrorKind::UniqueItems => (
            FieldErrorKind::Constraint,
            "array items must be unique".to_owned(),
        ),
        ValidationErrorKind::MinLength { limit } => (
            FieldErrorKind::Constraint,
            format!("string length is shorter than minimum {limit}"),
        ),
        ValidationErrorKind::MaxLength { limit } => (
            FieldErrorKind::Constraint,
            format!("string length exceeds maximum {limit}"),
        ),
        ValidationErrorKind::Pattern { pattern } => (
            FieldErrorKind::Constraint,
            format!(
                "value {} does not match pattern \"{pattern}\"",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::Format { format } => (
            FieldErrorKind::Constraint,
            format!(
                "value {} is not a valid \"{format}\"",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::Minimum { limit } => (
            FieldErrorKind::InvalidNumber,
            format!(
                "value {} is less than minimum {limit}",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::ExclusiveMinimum { limit } => (
            FieldErrorKind::InvalidNumber,
            format!(
                "value {} must be greater than {limit}",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::Maximum { limit } => (
            FieldErrorKind::InvalidNumber,
            format!(
                "value {} exceeds maximum {limit}",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::ExclusiveMaximum { limit } => (
            FieldErrorKind::InvalidNumber,
            format!(
                "value {} must be less than {limit}",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::MultipleOf { multiple_of } => (
            FieldErrorKind::InvalidNumber,
            format!(
                "value {} is not a multiple of {multiple_of}",
                short_value(&error.instance)
            ),
        ),
        ValidationErrorKind::MinProperties { limit } => {
            let count = error.instance.as_object().map_or(0, serde_json::Map::len);
            (
                FieldErrorKind::Constraint,
                format!("has {count} field(s), expected at least {limit}"),
            )
        }
        ValidationErrorKind::MaxProperties { limit } => {
            let count = error.instance.as_object().map_or(0, serde_json::Map::len);
            (
                FieldErrorKind::Constraint,
                format!("has {count} field(s), expected at most {limit}"),
            )
        }
        ValidationErrorKind::OneOfMultipleValid => (
            FieldErrorKind::Constraint,
            "matches more than one mutually exclusive schema variant".to_owned(),
        ),
        ValidationErrorKind::Contains => (
            FieldErrorKind::Constraint,
            "array lacks a required matching item".to_owned(),
        ),
        _ => (
            FieldErrorKind::Constraint,
            format!("violates schema rule at {}", error.schema_path),
        ),
    }
}

fn join_property_path(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}.{name}")
    }
}

fn join_instance_path(base_path: &str, pointer: &JSONPointer) -> String {
    let mut path = base_path.to_owned();
    for chunk in pointer.iter() {
        match chunk {
            PathChunk::Property(prop) => {
                path = join_property_path(&path, prop);
            }
            PathChunk::Index(idx) => {
                path.push('[');
                path.push_str(&idx.to_string());
                path.push(']');
            }
            PathChunk::Keyword(keyword) => {
                path = join_property_path(&path, keyword);
            }
        }
    }
    path
}

fn display_path(rel_path: &str) -> String {
    if rel_path.is_empty() {
        "root".to_owned()
    } else {
        rel_path.to_owned()
    }
}

fn short_value(value: &Value) -> String {
    match value {
        Value::String(text) => {
            if text.chars().count() <= 80 {
                value.to_string()
            } else {
                let prefix: String = text.chars().take(77).collect();
                serde_json::to_string(&format!("{prefix}..."))
                    .unwrap_or_else(|_| "\"...\"".to_owned())
            }
        }
        Value::Object(map) if map.is_empty() => "{}".to_owned(),
        Value::Object(map) => format!("{{... ({} keys)}}", map.len()),
        Value::Array(items) if items.is_empty() => "[]".to_owned(),
        Value::Array(items) => format!("[... ({} items)]", items.len()),
        other => other.to_string(),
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

fn dedupe_and_cap(issues: Vec<FieldError>) -> Vec<FieldError> {
    let mut seen: HashSet<(String, FieldErrorKind)> = HashSet::new();
    let mut out = Vec::new();
    let mut dropped = 0usize;
    for issue in issues {
        if !seen.insert((issue.path.clone(), issue.kind)) {
            continue;
        }
        if out.len() < MAX_REPORTED_ISSUES {
            out.push(issue);
        } else {
            dropped = dropped.saturating_add(1);
        }
    }
    if dropped > 0 {
        out.push(FieldError::new(
            "",
            FieldErrorKind::Constraint,
            format!("... and {dropped} more issue(s)."),
        ));
    }
    out
}
