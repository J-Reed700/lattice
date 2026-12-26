//! Checking a Hub address and token before they are saved.

use super::{
    SpokeError, SpokeHttpClient, MAX_RESPONSE_BYTES, MCP_PROTOCOL_VERSION, METADATA_REQUEST_TIMEOUT,
};
use crate::features::hub::spoke_client_wire::{
    auth_header_name, build_auth_header, read_bounded_bytes,
};
use serde_json::{json, Value};

impl SpokeHttpClient {
    /// Probes the remote hub's `/mcp` endpoint with an authenticated `tools/list`
    /// request and returns the tools the hub offers. The hub sends every client
    /// the same list, so it does not say which of them this token may use.
    pub async fn probe_connection(&self) -> Result<Vec<String>, SpokeError> {
        let url = self.endpoint("/mcp")?;
        let auth = build_auth_header(&self.token)?;
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        });
        let resp = self
            .http
            .post(url)
            .header(auth_header_name(), auth)
            .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION)
            .timeout(METADATA_REQUEST_TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|err| SpokeError::Transport(err.without_url().to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(SpokeError::Unauthorized);
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(SpokeError::Forbidden(
                "Hub rejected Host/Origin or client permissions (403)".into(),
            ));
        }
        if !status.is_success() {
            return Err(SpokeError::Protocol(format!("Hub returned HTTP {status}")));
        }
        let raw_bytes = read_bounded_bytes(resp, MAX_RESPONSE_BYTES).await?;
        let payload: Value = serde_json::from_slice(&raw_bytes)
            .map_err(|err| SpokeError::Protocol(format!("Invalid JSON response: {err}")))?;
        if let Some(rpc_err) = payload.get("error") {
            let msg = rpc_err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error from hub");
            return Err(SpokeError::Protocol(msg.to_owned()));
        }
        let tools_arr = payload
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SpokeError::Protocol(
                    "Endpoint did not return a valid MCP tools/list response".into(),
                )
            })?;
        let tools = tools_arr
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect();
        Ok(tools)
    }
}
