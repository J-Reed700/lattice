//! Byte-slice → f32 conversion with alignment validation.
//!
//! Critical for ARM (Apple Silicon, Raspberry Pi, ARM Linux) where
//! misaligned reads SIGBUS instead of slow-pathing like x86 does.
//!
//! Public surface (only what's actually used):
//! - `bytes_to_f32_slice` — zero-copy view, errors on misalignment
//! - `bytes_to_f32_vec` — always-safe copy into a properly-aligned `Vec<f32>`

use std::fmt::Write;

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

use crate::shared::error::{AppError, Result};

fn push_escaped_json(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(num) => {
            let _ = write!(out, "{num}");
        }
        Value::String(text) => push_escaped_json(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&str, &Value)> =
                map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            out.push('{');
            for (index, (key, val)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                push_escaped_json(key, out);
                out.push(':');
                write_canonical_json(val, out);
            }
            out.push('}');
        }
    }
}

/// Canonical JSON serialization of `value`: object keys sorted at every depth,
/// no whitespace. Two equal values always hash the same regardless of key order.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical_json(value, &mut out);
    out
}

/// Zero-copy view of bytes as `&[f32]`. Errors if the input is
/// misaligned for f32; callers wanting a fallback should use
/// `bytes_to_f32_vec` (always safe, copies).
pub fn bytes_to_f32_slice(bytes: &[u8]) -> Result<&[f32]> {
    if bytes.is_empty() {
        return Ok(&[]);
    }
    bytemuck::try_cast_slice(bytes)
        .map_err(|error| AppError::InvalidInput(format!("Invalid f32 byte slice: {error}")))
}

/// Copy bytes into a freshly-allocated `Vec<f32>`. Always safe — `Vec`
/// allocations are properly aligned regardless of the source pointer.
pub fn bytes_to_f32_vec(bytes: &[u8]) -> Result<Vec<f32>> {
    if !bytes.len().is_multiple_of(std::mem::size_of::<f32>()) {
        return Err(AppError::InvalidInput(format!(
            "Byte array length {} is not a multiple of f32 size (4 bytes)",
            bytes.len()
        )));
    }

    let float_count = bytes.len() / std::mem::size_of::<f32>();
    let mut floats = vec![0.0f32; float_count];

    bytemuck::cast_slice_mut(&mut floats).copy_from_slice(bytes);

    Ok(floats)
}

/// `value` as a JSON value. A failure is [`AppError::Serialization`], where a
/// bare `?` on serde's error would make it [`AppError::Json`].
///
/// # Errors
///
/// When `value` cannot be written as JSON.
pub fn to_json_value<T: Serialize + ?Sized>(value: &T) -> Result<Value> {
    serde_json::to_value(value).map_err(|error| AppError::Serialization(error.to_string()))
}

/// `value` read back as a `T`, failing as [`to_json_value`] does.
///
/// # Errors
///
/// When `value` is not a `T`.
pub fn from_json_value<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|error| AppError::Serialization(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_reads_back_and_a_wrong_shape_is_a_serialization_error() -> Result<()> {
        let value = to_json_value(&vec![1_u8, 2])?;
        assert_eq!(from_json_value::<Vec<u8>>(value.clone())?, [1, 2]);
        assert!(matches!(
            from_json_value::<String>(value),
            Err(AppError::Serialization(_))
        ));
        Ok(())
    }

    #[test]
    fn aligned_bytes_are_borrowed_without_copying() {
        let values = [1.25_f32, -3.5, 0.0];
        let decoded = bytes_to_f32_slice(bytemuck::cast_slice(&values)).unwrap();
        assert_eq!(decoded, values);
        assert_eq!(decoded.as_ptr(), values.as_ptr());
    }

    #[test]
    fn unaligned_bytes_can_be_copied_but_not_borrowed() {
        let mut buffer = [0_u8; 8];
        let offset = (0..4)
            .find(|offset| !(buffer.as_ptr() as usize + offset).is_multiple_of(4))
            .unwrap();
        let bytes = &mut buffer[offset..offset + 4];
        bytes.copy_from_slice(&1.25_f32.to_ne_bytes());
        assert!(bytes_to_f32_slice(bytes).is_err());
        assert_eq!(bytes_to_f32_vec(bytes).unwrap(), [1.25]);
    }

    #[test]
    fn empty_and_incomplete_inputs_are_handled() {
        assert!(bytes_to_f32_slice(&[]).unwrap().is_empty());
        assert!(bytes_to_f32_vec(&[]).unwrap().is_empty());
        assert!(bytes_to_f32_slice(&[0; 3]).is_err());
        assert!(bytes_to_f32_vec(&[0; 3]).is_err());
    }
}
