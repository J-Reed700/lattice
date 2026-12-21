//! Minimal JSON-RPC 2.0 envelope types and response builders.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

pub const JSONRPC_VERSION: &str = "2.0";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// Incoming JSON-RPC 2.0 request or notification message.
///
/// Differentiates an **absent** `"id"` field (`None` — notification, returns
/// HTTP `202 Accepted`) from an **explicit** `"id": null` (`Some(Value::Null)`
/// — request, must receive a JSON-RPC response with `"id": null`).
#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default, deserialize_with = "deserialize_present_id")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

fn deserialize_present_id<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

impl JsonRpcRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.jsonrpc != JSONRPC_VERSION {
            return Err("jsonrpc must be \"2.0\"");
        }
        if self.method.is_empty() {
            return Err("method must not be empty");
        }
        if let Some(id) = &self.id {
            if !(id.is_string() || id.is_number() || id.is_null()) {
                return Err("id must be a string, number, or null");
            }
        }
        Ok(())
    }

    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

pub fn ok_response(id: Value, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "result": result,
        })),
    )
        .into_response()
}

pub fn error_response(id: Value, code: i64, message: impl Into<String>) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "error": {
                "code": code,
                "message": message.into(),
            }
        })),
    )
        .into_response()
}

pub fn accepted_notification() -> Response {
    StatusCode::ACCEPTED.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_absent_id_from_explicit_null_id() {
        let notif: Result<JsonRpcRequest, _> = serde_json::from_value(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        assert!(notif.as_ref().is_ok_and(JsonRpcRequest::is_notification));
        assert_eq!(notif.ok().and_then(|r| r.id), None);

        let null_id_req: Result<JsonRpcRequest, _> = serde_json::from_value(json!({
            "jsonrpc": "2.0",
            "id": null,
            "method": "ping"
        }));
        assert!(null_id_req
            .as_ref()
            .is_ok_and(|r| !r.is_notification() && r.validate().is_ok()));
        assert_eq!(null_id_req.ok().and_then(|r| r.id), Some(Value::Null));
    }
}
