//! JSON Schema validation diagnostics for model contract retries.
//!
//! Uses [`jsonschema`] to report all structural, type, enum, length, and branch
//! mismatches with JSON paths so a single correction turn can fix every error.

use std::collections::HashSet;

use jsonschema::error::{TypeKind, ValidationErrorKind};
use jsonschema::paths::{JSONPointer, PathChunk};
use jsonschema::{JSONSchema, ValidationError};
use serde_json::Value;

/// Maximum number of mismatch lines included in a single retry prompt.
pub(super) const MAX_REPORTED_ISSUES: usize = 25;

/// Guard against infinite recursion on cyclic or deeply nested combinator schemas.
const MAX_COMBINATOR_DEPTH: usize = 8;

/// Validates `text` against `schema`, returning path-qualified mismatch messages.
///
/// Non-JSON-Schema placeholders (such as plain-text test markers) return an empty
/// list; malformed JSON returns a single `root` parse diagnostic.
pub(super) fn describe_schema_mismatches(text: &str, schema: &Value) -> Vec<String> {
    if !is_json_structure_schema(schema) {
        return Vec::new();
    }
    let value = match parse_json_for_diagnosis(text) {
        Ok(value) => value,
        Err(err) => return vec![format!("root: reply is not valid JSON ({err})")],
    };
    let mut raw_issues = Vec::new();
    validate_against_schema(&value, schema, "", 0, &mut raw_issues);
    dedupe_and_cap(raw_issues)
}

fn is_json_structure_schema(schema: &Value) -> bool {
    const KEYWORDS: &[&str] = &[
        "type",
        "properties",
        "required",
        "anyOf",
        "oneOf",
        "allOf",
        "items",
        "enum",
        "const",
        "$ref",
    ];
    schema
        .as_object()
        .is_some_and(|obj| KEYWORDS.iter().any(|key| obj.contains_key(*key)))
}

/// Attempts to parse JSON from a model reply, stripping optional markdown fences.
fn parse_json_for_diagnosis(text: &str) -> std::result::Result<Value, serde_json::Error> {
    let trimmed = text.trim();
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) => Ok(value),
        Err(first_err) => {
            let unfenced = trimmed
                .strip_prefix("```json")
                .or_else(|| trimmed.strip_prefix("```"))
                .and_then(|rest| rest.strip_suffix("```"))
                .map(str::trim);
            match unfenced {
                Some(inner) => serde_json::from_str::<Value>(inner).map_err(|_| first_err),
                None => Err(first_err),
            }
        }
    }
}

enum DiagnosticEntry {
    MissingRequired { path: String, fields: Vec<String> },
    Line(String),
}

fn validate_against_schema(
    value: &Value,
    schema: &Value,
    base_path: &str,
    depth: usize,
    issues: &mut Vec<String>,
) {
    let Ok(compiled) = JSONSchema::compile(schema) else {
        return;
    };
    let Err(errors) = compiled.validate(value) else {
        return;
    };
    let mut entries: Vec<DiagnosticEntry> = Vec::new();
    for error in errors {
        let rel_path = join_instance_path(base_path, &error.instance_path);
        let path = display_path(&rel_path);
        match &error.kind {
            ValidationErrorKind::Required { property } => {
                let name = property
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| property.to_string());
                if let Some(DiagnosticEntry::MissingRequired { fields, .. }) =
                    entries.iter_mut().find(|entry| {
                        matches!(entry, DiagnosticEntry::MissingRequired { path: p, .. } if p == &path)
                    })
                {
                    if !fields.contains(&name) {
                        fields.push(name);
                    }
                } else {
                    entries.push(DiagnosticEntry::MissingRequired {
                        path,
                        fields: vec![name],
                    });
                }
            }
            ValidationErrorKind::AnyOf | ValidationErrorKind::OneOfNotValid => {
                let mut branch_lines = Vec::new();
                collect_combinator_mismatches(&error, schema, &rel_path, depth, &mut branch_lines);
                for line in branch_lines {
                    entries.push(DiagnosticEntry::Line(line));
                }
            }
            _ => {
                entries.push(DiagnosticEntry::Line(format_validation_error(
                    &path, &error,
                )));
            }
        }
    }
    for entry in entries {
        match entry {
            DiagnosticEntry::MissingRequired { path, fields } => {
                issues.push(format!(
                    "{path}: missing required field(s): {}",
                    fields.join(", ")
                ));
            }
            DiagnosticEntry::Line(line) => issues.push(line),
        }
    }
}

fn collect_combinator_mismatches(
    error: &ValidationError<'_>,
    schema: &Value,
    rel_path: &str,
    depth: usize,
    issues: &mut Vec<String>,
) {
    let path = display_path(rel_path);
    if depth >= MAX_COMBINATOR_DEPTH {
        issues.push(format!("{path}: does not match any allowed schema variant"));
        return;
    }
    let Some(branches) = schema
        .pointer(&error.schema_path.to_string())
        .and_then(Value::as_array)
    else {
        issues.push(format!("{path}: does not match any allowed schema variant"));
        return;
    };

    let mut branch_probes: Vec<(Vec<String>, Option<String>)> = Vec::with_capacity(branches.len());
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
    if !allowed_kinds.is_empty() {
        issues.push(format!(
            "{path}: does not match any allowed schema variant (allowed kind: {})",
            allowed_kinds.join(", ")
        ));
    } else {
        issues.push(format!("{path}: does not match any allowed schema variant"));
    }
    if let Some((closest, _)) = branch_probes.iter().min_by_key(|(probe, _)| probe.len()) {
        issues.extend(closest.iter().cloned());
    }
}

fn format_validation_error(path: &str, error: &ValidationError<'_>) -> String {
    match &error.kind {
        ValidationErrorKind::AdditionalProperties { unexpected }
        | ValidationErrorKind::UnevaluatedProperties { unexpected } => {
            format!("{path}: unexpected field(s): {}", unexpected.join(", "))
        }
        ValidationErrorKind::Type {
            kind: TypeKind::Single(expected),
        } => format!(
            "{path}: expected \"{expected}\", got {}",
            json_type_name(&error.instance)
        ),
        ValidationErrorKind::Type {
            kind: TypeKind::Multiple(expected),
        } => {
            let names: Vec<String> = (*expected)
                .into_iter()
                .map(|ty| format!("\"{ty}\""))
                .collect();
            format!(
                "{path}: expected one of [{}], got {}",
                names.join(", "),
                json_type_name(&error.instance)
            )
        }
        ValidationErrorKind::Enum { options } => {
            if let Some(allowed) = options.as_array() {
                format!(
                    "{path}: value {} is not in allowed enum [{}]",
                    short_value(&error.instance),
                    format_enum_sample(allowed)
                )
            } else {
                format!(
                    "{path}: value {} is not allowed",
                    short_value(&error.instance)
                )
            }
        }
        ValidationErrorKind::Constant { expected_value } => format!(
            "{path}: expected {}, got {}",
            short_value(expected_value),
            short_value(&error.instance)
        ),
        ValidationErrorKind::MinItems { limit } => {
            let count = error.instance.as_array().map_or(0, Vec::len);
            format!("{path}: has {count} item(s), expected at least {limit}")
        }
        ValidationErrorKind::MaxItems { limit } => {
            let count = error.instance.as_array().map_or(0, Vec::len);
            format!("{path}: has {count} item(s), expected at most {limit}")
        }
        ValidationErrorKind::AdditionalItems { limit } => {
            format!("{path}: contains more than {limit} item(s)")
        }
        ValidationErrorKind::UniqueItems => format!("{path}: array items must be unique"),
        ValidationErrorKind::MinLength { limit } => {
            format!("{path}: string length is shorter than minimum {limit}")
        }
        ValidationErrorKind::MaxLength { limit } => {
            format!("{path}: string length exceeds maximum {limit}")
        }
        ValidationErrorKind::Pattern { pattern } => {
            format!(
                "{path}: value {} does not match pattern \"{pattern}\"",
                short_value(&error.instance)
            )
        }
        ValidationErrorKind::Format { format } => {
            format!(
                "{path}: value {} is not a valid \"{format}\"",
                short_value(&error.instance)
            )
        }
        ValidationErrorKind::Minimum { limit } => {
            format!(
                "{path}: value {} is less than minimum {limit}",
                short_value(&error.instance)
            )
        }
        ValidationErrorKind::ExclusiveMinimum { limit } => format!(
            "{path}: value {} must be greater than {limit}",
            short_value(&error.instance)
        ),
        ValidationErrorKind::Maximum { limit } => {
            format!(
                "{path}: value {} exceeds maximum {limit}",
                short_value(&error.instance)
            )
        }
        ValidationErrorKind::ExclusiveMaximum { limit } => format!(
            "{path}: value {} must be less than {limit}",
            short_value(&error.instance)
        ),
        ValidationErrorKind::MultipleOf { multiple_of } => format!(
            "{path}: value {} is not a multiple of {multiple_of}",
            short_value(&error.instance)
        ),
        ValidationErrorKind::MinProperties { limit } => {
            let count = error.instance.as_object().map_or(0, serde_json::Map::len);
            format!("{path}: has {count} field(s), expected at least {limit}")
        }
        ValidationErrorKind::MaxProperties { limit } => {
            let count = error.instance.as_object().map_or(0, serde_json::Map::len);
            format!("{path}: has {count} field(s), expected at most {limit}")
        }
        ValidationErrorKind::OneOfMultipleValid => {
            format!("{path}: matches more than one mutually exclusive schema variant")
        }
        ValidationErrorKind::Contains => {
            format!("{path}: array lacks a required matching item")
        }
        _ => format!("{path}: violates schema rule at {}", error.schema_path),
    }
}

fn join_instance_path(base_path: &str, pointer: &JSONPointer) -> String {
    let mut path = base_path.to_owned();
    for chunk in pointer.iter() {
        match chunk {
            PathChunk::Property(prop) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(prop);
            }
            PathChunk::Index(idx) => {
                path.push('[');
                path.push_str(&idx.to_string());
                path.push(']');
            }
            PathChunk::Keyword(keyword) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(keyword);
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

fn dedupe_and_cap(issues: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut dropped = 0usize;
    for issue in issues {
        if !seen.insert(issue.clone()) {
            continue;
        }
        if out.len() < MAX_REPORTED_ISSUES {
            out.push(issue);
        } else {
            dropped = dropped.saturating_add(1);
        }
    }
    if dropped > 0 {
        out.push(format!("... and {dropped} more issue(s)."));
    }
    out
}
