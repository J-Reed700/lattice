//! Shared JSON diagnostic helpers for schema validation and field readers.

use serde_json::Value;

pub(super) fn json_type_name(value: &Value) -> &'static str {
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

pub(super) fn type_mismatch(expected: &str, got: &Value) -> String {
    format!("expected \"{expected}\", got {}", json_type_name(got))
}
