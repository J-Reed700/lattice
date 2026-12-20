//! Minimal JSON-RPC 2.0 envelope types and response builders.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

pub const JSONRPC_VERSION: &str = "2.0";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// Incoming JSON-RPC 2.0 request or notification message.
#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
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
