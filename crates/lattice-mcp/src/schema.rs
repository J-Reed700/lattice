//! MCP tool parameter schemas (`search`, `read`, `recall`, `import`) and `tools/list` metadata.

use schemars::{schema_for, JsonSchema};
use serde::Deserialize;
use serde_json::{json, Value};

pub const TOOL_SEARCH: &str = "search";
pub const TOOL_READ: &str = "read";
pub const TOOL_RECALL: &str = "recall";
pub const TOOL_IMPORT: &str = "import";

/// Input schema for the `search` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchParams {
    /// Natural-language or keyword search query.
    pub query: String,
    /// Optional list of vault (space) IDs to search. Omit to search all granted vaults.
    #[serde(default)]
    pub vaults: Option<Vec<String>>,
    /// Optional maximum number of passages to return (1..=50).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Input schema for the `read` tool.
///
/// Provide exactly one of `passageId` or `documentId`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadParams {
    /// Stable passage (chunk) ID returned by `search` or `recall` evidence.
    #[serde(default)]
    pub passage_id: Option<String>,
    /// Document ID to read sequentially.
    #[serde(default)]
    pub document_id: Option<String>,
    /// Optional keyset cursor returned by a previous `read` call.
    #[serde(default)]
    pub cursor: Option<String>,
}

/// Input schema for the `recall` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecallParams {
    /// Optional text filter over remembered facts.
    #[serde(default)]
    pub query: Option<String>,
    /// Optional list of vault (space) IDs to filter. Omit for all granted scopes.
    #[serde(default)]
    pub vaults: Option<Vec<String>>,
    /// Optional list of fact kinds to filter (e.g. `constraint`, `decision`, `preference`).
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Optional keyset cursor returned by a previous `recall` call.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Optional maximum number of memory facts to return in this page (1..=100).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Input schema for the `import` tool (adopts a previously staged blob into the hub library).
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportArgs {
    /// 64-character lowercase SHA-256 hex digest of a blob previously uploaded via `PUT /v1/blobs/{sha256}`.
    pub sha256: String,
    /// Original safe single-segment filename (no path separators or traversal segments).
    pub filename: String,
    /// Optional MIME media type (e.g. `application/pdf`).
    #[serde(default)]
    pub mime_type: Option<String>,
    /// Optional destination vault (space) ID.
    #[serde(default)]
    pub vault: Option<String>,
    /// Optional display title; defaults to `filename` when omitted.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional original source URL recorded on the document.
    #[serde(default)]
    pub source_url: Option<String>,
    /// Optional originating spoke instance ID recorded in provenance.
    #[serde(default)]
    pub origin_instance: Option<String>,
}

/// Builds the JSON Schema object for a tool input parameter struct.
fn input_schema<T: JsonSchema>() -> Value {
    let schema = schema_for!(T);
    let mut value = serde_json::to_value(schema).unwrap_or_else(|_| json!({ "type": "object" }));
    if let Some(obj) = value.as_object_mut() {
        obj.remove("$schema");
    }
    value
}

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn import_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Returns the `tools` array for the MCP `tools/list` response.
///
/// Omits `import` on read-only hubs where no `Ingestor` is wired.
pub fn tool_definitions(include_import: bool) -> Value {
    let mut tools = vec![
        json!({
            "name": TOOL_SEARCH,
            "description": "Search the granted Lattice library vaults for relevant passages with citations.",
            "inputSchema": input_schema::<SearchParams>(),
            "annotations": read_only_annotations(),
        }),
        json!({
            "name": TOOL_READ,
            "description": "Read full source text for a passage or document within granted vaults.",
            "inputSchema": input_schema::<ReadParams>(),
            "annotations": read_only_annotations(),
        }),
        json!({
            "name": TOOL_RECALL,
            "description": "Recall remembered facts from the Lattice memory ledger within granted scopes.",
            "inputSchema": input_schema::<RecallParams>(),
            "annotations": read_only_annotations(),
        }),
    ];

    if include_import {
        tools.push(json!({
            "name": TOOL_IMPORT,
            "description": "Adopt a previously staged blob (uploaded via PUT /v1/blobs/{sha256}) into the hub library.",
            "inputSchema": input_schema::<ImportArgs>(),
            "annotations": import_annotations(),
        }));
    }

    Value::Array(tools)
}
