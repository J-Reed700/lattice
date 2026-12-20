//! MCP tool parameter schemas (`search`, `read`, `recall`, `import`, `remember`, `revise`)
//! and `tools/list` metadata.

use schemars::{schema_for, JsonSchema};
use serde::Deserialize;
use serde_json::{json, Value};

pub const TOOL_SEARCH: &str = "search";
pub const TOOL_READ: &str = "read";
pub const TOOL_RECALL: &str = "recall";
pub const TOOL_IMPORT: &str = "import";
pub const TOOL_REMEMBER: &str = "remember";
pub const TOOL_REVISE: &str = "revise";

/// Controls which optional write/ingest tools are advertised in `tools/list`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolAvailability {
    pub import: bool,
    pub remember: bool,
    pub revise: bool,
}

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

/// Evidence citation attached to a `remember` or `revise` proposal.
///
/// Trust is always resolved server-side from source provenance, never from caller input.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceArg {
    /// Source document ID supporting this memory proposal.
    pub document_id: String,
    /// Optional stable passage (chunk) ID within the document.
    #[serde(default)]
    pub passage_id: Option<String>,
    /// Optional short verbatim quote excerpt.
    #[serde(default)]
    pub quote: Option<String>,
}

/// Input schema for the `remember` tool (proposes a new memory fact).
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RememberArgs {
    /// Client-scoped idempotency key (max 128 UTF-8 bytes) for safe retries.
    pub operation_id: String,
    /// Natural-language statement of the proposed fact.
    pub statement: String,
    /// Fact kind (`constraint`, `goal`, `decision`, `user_fact`, `preference`, `open_question`, `established_fact`, `unresolved_change`).
    pub kind: String,
    /// Target scope (`personal` or `space`).
    pub scope: String,
    /// Destination vault (space) ID. Required when `scope` is `space`; rejected when `scope` is `personal`.
    #[serde(default)]
    pub vault: Option<String>,
    /// Optional RFC 3339 timestamp when the fact became valid.
    #[serde(default)]
    pub valid_from: Option<String>,
    /// Optional RFC 3339 timestamp when the fact ceased to apply.
    #[serde(default)]
    pub valid_until: Option<String>,
    /// Optional supporting source citations (empty evidence is always queued for owner review).
    #[serde(default)]
    pub evidence: Option<Vec<EvidenceArg>>,
    /// Optional originating spoke instance ID recorded in provenance.
    #[serde(default)]
    pub origin_instance: Option<String>,
}

/// Input schema for the `revise` tool (proposes correcting, forgetting, or verifying a memory fact).
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviseArgs {
    /// Client-scoped idempotency key (max 128 UTF-8 bytes) for safe retries.
    pub operation_id: String,
    /// Identifier of the target memory fact (resolved under caller's read scope).
    pub memory_id: String,
    /// Revision action (`correct`, `forget`, or `verify`).
    pub action: String,
    /// Replacement statement. Required when `action` is `correct`; rejected for `forget` and `verify`.
    #[serde(default)]
    pub statement: Option<String>,
    /// Optional explanation shown in the owner's review queue.
    #[serde(default)]
    pub reason: Option<String>,
    /// Optional supporting source citations.
    #[serde(default)]
    pub evidence: Option<Vec<EvidenceArg>>,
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

fn non_destructive_write_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn destructive_write_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": true,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Returns the `tools` array for the MCP `tools/list` response.
///
/// Optional write/ingest tools are omitted on deployments where the
/// corresponding ports are not wired.
pub fn tool_definitions(available: ToolAvailability) -> Value {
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

    if available.import {
        tools.push(json!({
            "name": TOOL_IMPORT,
            "description": "Adopt a previously staged blob (uploaded via PUT /v1/blobs/{sha256}) into the hub library.",
            "inputSchema": input_schema::<ImportArgs>(),
            "annotations": non_destructive_write_annotations(),
        }));
    }

    if available.remember {
        tools.push(json!({
            "name": TOOL_REMEMBER,
            "description": "Propose a new memory fact for owner review (or auto-accept for trusted, evidenced space facts when enabled).",
            "inputSchema": input_schema::<RememberArgs>(),
            "annotations": non_destructive_write_annotations(),
        }));
    }

    if available.revise {
        tools.push(json!({
            "name": TOOL_REVISE,
            "description": "Propose correcting, forgetting, or verifying an existing remembered fact for owner review.",
            "inputSchema": input_schema::<ReviseArgs>(),
            "annotations": destructive_write_annotations(),
        }));
    }

    Value::Array(tools)
}
