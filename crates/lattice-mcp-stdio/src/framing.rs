//! Bounded newline-delimited JSON-RPC framing helpers.

use std::io;

use serde_json::{json, Value};
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Maximum single JSON-RPC frame size read from stdin (1 MiB).
///
/// Protocol & memory-safety bound: aligned with `lattice-mcp`'s
/// `MAX_JSONRPC_BODY_BYTES` (1 MiB) so oversized frames fail fast locally at
/// the stdio boundary instead of round-tripping to the hub and failing with a
/// generic HTTP 413 (`-32000`), while preventing unbounded allocation if a stdio
/// client sends malformed or runaway data without a newline delimiter.
pub const MAX_STDIN_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("input line exceeded maximum frame size of {max_bytes} bytes")]
    TooLarge { max_bytes: usize },
    #[error("input line is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error("I/O error reading frame: {0}")]
    Io(#[from] io::Error),
}

/// Reads a single `\n`-delimited UTF-8 line without buffering more than `max_bytes`.
///
/// If a line exceeds `max_bytes`, the remainder of that line is drained up to the next
/// `\n` (or EOF) so subsequent frames stay synchronized.
pub async fn read_bounded_line<R>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, FrameError>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    let mut saw_any = false;
    let mut overflowed = false;

    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            break;
        }
        saw_any = true;

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !overflowed {
                let slice = available.get(..pos).unwrap_or(&[]);
                if buf.len().saturating_add(slice.len()) > max_bytes {
                    overflowed = true;
                } else {
                    buf.extend_from_slice(slice);
                }
            }
            reader.consume(pos + 1);
            break;
        }

        let len = available.len();
        if !overflowed {
            if buf.len().saturating_add(len) > max_bytes {
                overflowed = true;
                buf.clear();
            } else {
                buf.extend_from_slice(available);
            }
        }
        reader.consume(len);
    }

    if overflowed {
        return Err(FrameError::TooLarge { max_bytes });
    }

    if buf.last() == Some(&b'\r') {
        buf.pop();
    }

    let line = String::from_utf8(buf)?;
    Ok(Some(line))
}

/// Extracts the JSON-RPC `id` field when present (returns `None` for notifications or non-objects).
pub fn extract_request_id(value: &Value) -> Option<Value> {
    value.as_object().and_then(|obj| obj.get("id")).cloned()
}

/// Returns `true` when the parsed JSON-RPC message is an `initialize` request.
pub fn is_initialize_request(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|obj| obj.get("method"))
        .and_then(Value::as_str)
        == Some("initialize")
}

/// Extracts `result.protocolVersion` from a JSON-RPC `initialize` response body.
pub fn extract_negotiated_protocol_version(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value
        .get("result")
        .and_then(|r| r.get("protocolVersion"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Formats a compact single-line JSON-RPC 2.0 error response ending in `\n`.
pub fn jsonrpc_error_line(id: Option<Value>, code: i64, message: &str) -> String {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message,
        }
    });
    format!("{payload}\n")
}

/// Parses an HTTP JSON response body and serializes it as a single compact line ending in `\n`.
pub fn compact_json_line(body: &[u8]) -> Result<String, serde_json::Error> {
    let value: Value = serde_json::from_slice(body)?;
    let mut line = serde_json::to_string(&value)?;
    line.push('\n');
    Ok(line)
}

#[cfg(test)]
mod tests {
    use tokio::io::BufReader;

    use super::*;

    #[tokio::test]
    async fn read_bounded_line_handles_crlf_and_eof_without_newline() {
        let input = b"{\"a\":1}\r\n{\"b\":2}";
        let mut reader = BufReader::new(&input[..]);

        let first = read_bounded_line(&mut reader, 64).await;
        assert_eq!(first.ok().flatten(), Some("{\"a\":1}".to_owned()));

        let second = read_bounded_line(&mut reader, 64).await;
        assert_eq!(second.ok().flatten(), Some("{\"b\":2}".to_owned()));

        let eof = read_bounded_line(&mut reader, 64).await;
        assert_eq!(eof.ok().flatten(), None);
    }

    #[tokio::test]
    async fn read_bounded_line_rejects_oversized_and_resyncs() {
        let input = b"0123456789abcdef\nnext\n";
        let mut reader = BufReader::new(&input[..]);

        let err = read_bounded_line(&mut reader, 8).await;
        assert!(matches!(err, Err(FrameError::TooLarge { max_bytes: 8 })));

        let next = read_bounded_line(&mut reader, 8).await;
        assert_eq!(next.ok().flatten(), Some("next".to_owned()));
    }

    #[test]
    fn compacts_pretty_json_and_builds_error_envelope() {
        let pretty = b"{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 1,\n  \"result\": {}\n}";
        let compact = compact_json_line(pretty);
        assert_eq!(
            compact.ok(),
            Some("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n".to_owned())
        );

        let err = jsonrpc_error_line(Some(json!(42)), -32001, "unauthorized");
        assert_eq!(
            err,
            "{\"jsonrpc\":\"2.0\",\"id\":42,\"error\":{\"code\":-32001,\"message\":\"unauthorized\"}}\n"
        );
    }

    #[test]
    fn extracts_initialize_version_and_id() {
        let req = json!({"jsonrpc": "2.0", "id": "abc", "method": "initialize"});
        assert!(is_initialize_request(&req));
        assert_eq!(extract_request_id(&req), Some(json!("abc")));

        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(!is_initialize_request(&notif));
        assert_eq!(extract_request_id(&notif), None);

        let resp = br#"{"jsonrpc":"2.0","id":"abc","result":{"protocolVersion":"2025-06-18"}}"#;
        assert_eq!(
            extract_negotiated_protocol_version(resp),
            Some("2025-06-18".to_owned())
        );
    }

    #[test]
    fn max_stdin_frame_bytes_matches_hub_jsonrpc_body_limit() {
        assert_eq!(MAX_STDIN_FRAME_BYTES, 1024 * 1024);
    }
}
