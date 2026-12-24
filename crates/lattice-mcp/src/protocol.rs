//! Stateless Streamable HTTP MCP router (`POST /mcp`, `GET|HEAD|PUT /v1/blobs/{sha256}`,
//! `GET /v1/sync/documents`, `GET /v1/sync/memories`, `GET /health`).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use lattice_hub::domain::{
    Capability, ContentDigest, Cursor, EvidenceRef, FactKind, FactScope, GrantableSensitivity,
    ImportFilename, ImportMeta, ImportRequest, MemoryId, OperationId, PassageId, PassageQuery,
    Principal, ProposeRequest, RecallQuery, ReviseRequest, RevisionAction, SourceRef, Validity,
    VaultId, VaultSelector, MAX_EVIDENCE_REFS,
};
use lattice_hub::Hub;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{require_auth, Authenticator};
use crate::blobs::{handle_blob_get, handle_blob_head, handle_blob_put};
use crate::jsonrpc::{
    accepted_notification, error_response, ok_response, JsonRpcRequest, INVALID_PARAMS,
    INVALID_REQUEST, METHOD_NOT_FOUND, PARSE_ERROR,
};
use crate::render;
use crate::schema::{
    tool_definitions, EvidenceArg, ImportArgs, ReadParams, RecallParams, RememberArgs, ReviseArgs,
    SearchParams, ToolAvailability, TOOL_IMPORT, TOOL_READ, TOOL_RECALL, TOOL_REMEMBER,
    TOOL_REVISE, TOOL_SEARCH,
};
use crate::security::{enforce_origin_host, OriginHostPolicy};
use crate::sync::{handle_proposal_withdraw, handle_sync_documents, handle_sync_memories};
use crate::version::{self, ProtocolVersion};

/// Server identifier advertised in `initialize`.
pub const SERVER_NAME: &str = "lattice-hub";

/// Server version advertised in `initialize`.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum accepted JSON-RPC request body on `POST /mcp` (1 MiB).
///
/// Security/DoS bound: protects the server from excessive memory allocation on
/// control-plane JSON-RPC requests; large binary uploads use the separate
/// streaming blob route in P2 rather than JSON tool arguments.
pub const MAX_JSONRPC_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) hub: Hub,
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeParams {
    #[serde(default)]
    protocol_version: Option<String>,
}

/// Builds the stateless Streamable HTTP MCP [`Router`].
///
/// Routes:
/// - `POST /mcp`: authenticated JSON-RPC 2.0 endpoint supporting `2025-06-18`,
///   `2025-03-26`, and `2024-11-05` with no `Mcp-Session-Id` requirement (1 MiB
///   body limit applied specifically to this route).
/// - `GET|HEAD|PUT /v1/blobs/{sha256}`: authenticated streaming blob endpoint
///   with `DefaultBodyLimit::disable()` so uploads/downloads stream without
///   buffering whole payloads in RAM.
/// - `GET /v1/sync/documents`: authenticated paginated document manifest for
///   hub → local pull sync (requires `Capability::Sync`).
/// - `GET /v1/sync/memories`: authenticated paginated memory sync feed with
///   explicit status tombstones (requires `Capability::Sync`).
/// - `GET /health`: minimal unauthenticated liveness check (`{"status":"ok"}`).
///
/// Every route is wrapped in [`OriginHostPolicy`] validation (DNS-rebinding and
/// browser CSRF/CORS guard) running **before** [`require_auth`], so CORS
/// preflight `OPTIONS` requests for allowlisted origins receive `204 No Content`
/// with CORS headers without requiring bearer auth while disallowed origins are
/// rejected with `403`. All non-preflight routes except `/health` run
/// [`require_auth`] **before** body limits or body extractors, so
/// unauthenticated requests are rejected on headers with zero body bytes
/// buffered.
pub fn router(hub: Hub, auth: Arc<dyn Authenticator>, security: OriginHostPolicy) -> Router {
    let state = AppState { hub };
    let authenticated = Router::new()
        .route(
            "/mcp",
            post(handle_mcp_post).layer(DefaultBodyLimit::max(MAX_JSONRPC_BODY_BYTES)),
        )
        .route(
            "/v1/blobs/{sha256}",
            get(handle_blob_get)
                .head(handle_blob_head)
                .put(handle_blob_put)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/sync/documents", get(handle_sync_documents))
        .route("/v1/sync/memories", get(handle_sync_memories))
        .route("/v1/proposals/{id}", delete(handle_proposal_withdraw))
        .layer(middleware::from_fn_with_state(auth, require_auth));

    Router::new()
        .merge(authenticated)
        .route("/health", get(handle_health))
        .layer(middleware::from_fn_with_state(
            security,
            enforce_origin_host,
        ))
        .with_state(state)
}

async fn handle_health() -> impl IntoResponse {
    (StatusCode::OK, Json(json!({ "status": "ok" })))
}

async fn handle_mcp_post(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let header_version = match version::from_headers(&headers) {
        Ok(ver) => ver,
        Err(reason) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_protocol_version", "reason": reason })),
            )
                .into_response();
        }
    };

    let raw_value: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return error_response(Value::Null, PARSE_ERROR, "invalid JSON payload"),
    };

    let req: JsonRpcRequest = match serde_json::from_value(raw_value) {
        Ok(req) => req,
        Err(_) => {
            return error_response(
                Value::Null,
                INVALID_REQUEST,
                "invalid JSON-RPC 2.0 request envelope",
            );
        }
    };

    if let Err(msg) = req.validate() {
        // Per JSON-RPC 2.0 §5, respond with `id: null` if the incoming id itself is invalid.
        let safe_id = match req.id {
            Some(ref id) if id.is_string() || id.is_number() || id.is_null() => id.clone(),
            _ => Value::Null,
        };
        return error_response(safe_id, INVALID_REQUEST, msg);
    }

    if req.is_notification() {
        return accepted_notification();
    }

    let id = req.id.unwrap_or(Value::Null);
    dispatch_request(
        &state.hub,
        &principal,
        header_version,
        id,
        req.method,
        req.params,
    )
    .await
}

async fn dispatch_request(
    hub: &Hub,
    principal: &Principal,
    header_version: ProtocolVersion,
    id: Value,
    method: String,
    params: Option<Value>,
) -> Response {
    match method.as_str() {
        "initialize" => handle_initialize(id, params),
        "ping" => ok_response(id, json!({})),
        "tools/list" => {
            let grant = principal.grant();
            let caps = grant.capabilities();
            let can_read = grant.read_ceiling().is_some();
            let can_write = !grant.write_vaults().is_empty();
            let has_read_vaults = !grant.read_vaults().is_empty();
            let can_recall_personal = grant.include_personal_memory()
                && grant
                    .read_ceiling()
                    .is_some_and(|c| c >= GrantableSensitivity::PERSONAL);
            ok_response(
                id,
                json!({
                    "tools": tool_definitions(ToolAvailability {
                        search: caps.contains(Capability::Search) && can_read && has_read_vaults,
                        read: caps.contains(Capability::Read) && can_read && has_read_vaults,
                        recall: caps.contains(Capability::Recall)
                            && can_read
                            && (has_read_vaults || can_recall_personal),
                        import: hub.supports_import()
                            && caps.contains(Capability::Import)
                            && can_write,
                        remember: hub.supports_remember()
                            && caps.contains(Capability::Propose)
                            && can_write,
                        revise: hub.supports_revise()
                            && caps.contains(Capability::Recall)
                            && caps.contains(Capability::Revise)
                            && can_read
                            && (has_read_vaults || can_recall_personal)
                            && can_write,
                    })
                }),
            )
        }
        "tools/call" => handle_tool_call(hub, principal, header_version, id, params).await,
        _ => error_response(id, METHOD_NOT_FOUND, format!("method not found: {method}")),
    }
}

fn handle_initialize(id: Value, params: Option<Value>) -> Response {
    let requested = match params {
        Some(value) => match serde_json::from_value::<InitializeParams>(value) {
            Ok(parsed) => parsed.protocol_version,
            Err(_) => {
                return error_response(id, INVALID_PARAMS, "invalid initialize params");
            }
        },
        None => None,
    };

    let negotiated = ProtocolVersion::negotiate(requested.as_deref());
    ok_response(
        id,
        json!({
            "protocolVersion": negotiated.as_str(),
            "capabilities": {
                "tools": {},
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "version": SERVER_VERSION,
            }
        }),
    )
}

async fn handle_tool_call(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    id: Value,
    params: Option<Value>,
) -> Response {
    let Some(raw_params) = params else {
        return error_response(id, INVALID_PARAMS, "missing tools/call params");
    };
    let call: ToolCallParams = match serde_json::from_value(raw_params) {
        Ok(call) => call,
        Err(_) => return error_response(id, INVALID_PARAMS, "invalid tools/call params"),
    };

    let arguments = call.arguments.unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return error_response(id, INVALID_PARAMS, "tool arguments must be a JSON object");
    }

    let result = match call.name.as_str() {
        TOOL_SEARCH => call_search(hub, principal, version, arguments).await,
        TOOL_READ => call_read(hub, principal, version, arguments).await,
        TOOL_RECALL => call_recall(hub, principal, version, arguments).await,
        TOOL_IMPORT => call_import(hub, principal, version, arguments).await,
        TOOL_REMEMBER => call_remember(hub, principal, version, arguments).await,
        TOOL_REVISE => call_revise(hub, principal, version, arguments).await,
        other => {
            return error_response(id, INVALID_PARAMS, format!("unknown tool: {other}"));
        }
    };

    match result {
        Ok(tool_result) => ok_response(id, tool_result),
        Err((code, message)) => error_response(id, code, message),
    }
}

async fn call_search(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let params: SearchParams = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid search arguments: {err}")))?;

    let vaults = parse_vault_selector(params.vaults).map_err(|msg| (INVALID_PARAMS, msg))?;
    let mut query = PassageQuery::new(params.query, vaults);
    if let Some(limit) = params.limit {
        query = query.with_limit(limit);
    }

    match hub.search(principal, query).await {
        Ok(page) => Ok(render::search_page(version, &page)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

async fn call_read(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let params: ReadParams = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid read arguments: {err}")))?;

    let source_ref = match (params.passage_id, params.document_id) {
        (Some(passage_id), None) => {
            let pid =
                PassageId::new(passage_id).map_err(|err| (INVALID_PARAMS, err.to_string()))?;
            SourceRef::Passage(pid)
        }
        (None, Some(document_id)) => {
            if document_id.trim().is_empty() {
                return Err((INVALID_PARAMS, "document id cannot be empty".to_owned()));
            }
            SourceRef::Document { id: document_id }
        }
        (Some(_), Some(_)) => {
            return Err((
                INVALID_PARAMS,
                "provide exactly one of passageId or documentId, not both".to_owned(),
            ));
        }
        (None, None) => {
            return Err((
                INVALID_PARAMS,
                "provide either passageId or documentId".to_owned(),
            ));
        }
    };

    let cursor = match params.cursor {
        Some(raw) => match Cursor::new(raw) {
            Ok(cursor) => Some(cursor),
            Err(err) => {
                return Ok(render::tool_error(
                    version,
                    "invalid_cursor",
                    err.to_string(),
                ));
            }
        },
        None => None,
    };

    match hub.read(principal, source_ref, cursor).await {
        Ok(page) => Ok(render::read_page(version, &page)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

async fn call_recall(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let params: RecallParams = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid recall arguments: {err}")))?;

    let vaults = parse_vault_selector(params.vaults).map_err(|msg| (INVALID_PARAMS, msg))?;
    let mut query = RecallQuery::new(vaults);

    if let Some(text) = params.query {
        query = query.with_text(text);
    }

    if let Some(raw_kinds) = params.kinds {
        let mut kinds = Vec::with_capacity(raw_kinds.len());
        for raw in raw_kinds {
            let kind = raw
                .parse::<FactKind>()
                .map_err(|err| (INVALID_PARAMS, err.to_string()))?;
            kinds.push(kind);
        }
        query = query.with_kinds(kinds);
    }

    if let Some(raw_cursor) = params.cursor {
        match Cursor::new(raw_cursor) {
            Ok(cursor) => query = query.with_cursor(cursor),
            Err(err) => {
                return Ok(render::tool_error(
                    version,
                    "invalid_cursor",
                    err.to_string(),
                ));
            }
        }
    }

    if let Some(limit) = params.limit {
        query = query.with_limit(limit);
    }

    match hub.recall(principal, query).await {
        Ok(page) => Ok(render::recall_page(version, &page)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

async fn call_import(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let args: ImportArgs = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid import arguments: {err}")))?;

    let blob = ContentDigest::from_hex(&args.sha256)
        .map_err(|err| (INVALID_PARAMS, format!("invalid sha256: {err}")))?;
    let filename = ImportFilename::new(args.filename)
        .map_err(|err| (INVALID_PARAMS, format!("invalid filename: {err}")))?;

    let mut meta = ImportMeta::new(filename);
    if let Some(mime_type) = args.mime_type.filter(|s| !s.trim().is_empty()) {
        meta = meta.with_mime_type(mime_type);
    }
    if let Some(raw_vault) = args.vault {
        let vault = VaultId::new(raw_vault).map_err(|err| (INVALID_PARAMS, err.to_string()))?;
        meta = meta.with_target_vault(vault);
    }
    if let Some(title) = args.title.filter(|s| !s.trim().is_empty()) {
        meta = meta.with_title(title);
    }
    if let Some(source_url) = args.source_url.filter(|s| !s.trim().is_empty()) {
        meta = meta.with_source_url(source_url);
    }

    let request = ImportRequest { blob, meta };
    match hub.import(principal, request).await {
        Ok(receipt) => Ok(render::import_receipt(version, &receipt)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

async fn call_remember(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let args: RememberArgs = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid remember arguments: {err}")))?;

    let operation_id = OperationId::new(args.operation_id)
        .map_err(|err| (INVALID_PARAMS, format!("invalid operationId: {err}")))?;
    let kind = args
        .kind
        .parse::<FactKind>()
        .map_err(|err| (INVALID_PARAMS, format!("invalid kind: {err}")))?;

    let scope = match (args.scope.as_str(), args.vault) {
        ("personal", None) => FactScope::Personal,
        ("personal", Some(_)) => {
            return Err((
                INVALID_PARAMS,
                "vault must not be provided when scope is \"personal\"".to_owned(),
            ));
        }
        ("space", Some(raw_vault)) => {
            let vault = VaultId::new(raw_vault).map_err(|err| (INVALID_PARAMS, err.to_string()))?;
            FactScope::Space(vault)
        }
        ("space", None) => {
            return Err((
                INVALID_PARAMS,
                "vault is required when scope is \"space\"".to_owned(),
            ));
        }
        (other, _) => {
            return Err((
                INVALID_PARAMS,
                format!("invalid scope \"{other}\": expected \"personal\" or \"space\""),
            ));
        }
    };

    let valid_from = parse_optional_rfc3339(args.valid_from, "validFrom")?;
    let valid_until = parse_optional_rfc3339(args.valid_until, "validUntil")?;
    let validity = Validity {
        valid_from,
        valid_until,
        verified_at: None,
    };

    let evidence = parse_evidence(args.evidence)?;

    let request = ProposeRequest::new(
        operation_id,
        args.statement,
        kind,
        scope,
        validity,
        evidence,
    )
    .map_err(|err| (INVALID_PARAMS, err.to_string()))?;

    match hub.propose(principal, request).await {
        Ok(receipt) => Ok(render::proposal_receipt(version, &receipt)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

async fn call_revise(
    hub: &Hub,
    principal: &Principal,
    version: ProtocolVersion,
    arguments: Value,
) -> Result<Value, (i64, String)> {
    let args: ReviseArgs = serde_json::from_value(arguments)
        .map_err(|err| (INVALID_PARAMS, format!("invalid revise arguments: {err}")))?;

    let operation_id = OperationId::new(args.operation_id)
        .map_err(|err| (INVALID_PARAMS, format!("invalid operationId: {err}")))?;
    let target_memory_id = MemoryId::new(args.memory_id)
        .map_err(|err| (INVALID_PARAMS, format!("invalid memoryId: {err}")))?;

    let action = match (args.action.as_str(), args.statement) {
        ("correct", Some(statement)) => {
            RevisionAction::correct(statement).map_err(|err| (INVALID_PARAMS, err.to_string()))?
        }
        ("correct", None) => {
            return Err((
                INVALID_PARAMS,
                "statement is required when action is \"correct\"".to_owned(),
            ));
        }
        ("forget", None) => RevisionAction::Forget,
        ("verify", None) => RevisionAction::Verify,
        ("forget" | "verify", Some(_)) => {
            return Err((
                INVALID_PARAMS,
                "statement must not be provided when action is \"forget\" or \"verify\"".to_owned(),
            ));
        }
        (other, _) => {
            return Err((
                INVALID_PARAMS,
                format!(
                    "invalid action \"{other}\": expected \"correct\", \"forget\", or \"verify\""
                ),
            ));
        }
    };

    let evidence = parse_evidence(args.evidence)?;

    let request = ReviseRequest::new(
        operation_id,
        target_memory_id,
        action,
        args.reason,
        evidence,
    )
    .map_err(|err| (INVALID_PARAMS, err.to_string()))?;

    match hub.revise(principal, request).await {
        Ok(receipt) => Ok(render::proposal_receipt(version, &receipt)),
        Err(err) => Ok(render::hub_error(version, &err)),
    }
}

fn parse_optional_rfc3339(
    raw: Option<String>,
    field: &'static str,
) -> Result<Option<DateTime<Utc>>, (i64, String)> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let parsed = DateTime::parse_from_rfc3339(value.trim())
        .map_err(|err| (INVALID_PARAMS, format!("invalid {field}: {err}")))?;
    Ok(Some(parsed.with_timezone(&Utc)))
}

fn parse_evidence(raw: Option<Vec<EvidenceArg>>) -> Result<Vec<EvidenceRef>, (i64, String)> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    if list.len() > MAX_EVIDENCE_REFS {
        return Err((
            INVALID_PARAMS,
            format!("evidence list exceeds maximum of {MAX_EVIDENCE_REFS} references"),
        ));
    }
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        if item.document_id.trim().is_empty() || item.document_id.trim() != item.document_id {
            return Err((
                INVALID_PARAMS,
                "evidence documentId cannot be empty or have leading/trailing whitespace"
                    .to_owned(),
            ));
        }
        let passage_id =
            match item.passage_id {
                Some(pid) => Some(PassageId::new(pid).map_err(|err| {
                    (INVALID_PARAMS, format!("invalid evidence passageId: {err}"))
                })?),
                None => None,
            };
        out.push(EvidenceRef {
            document_id: item.document_id,
            passage_id,
            quote: item.quote,
        });
    }
    Ok(out)
}

fn parse_vault_selector(raw: Option<Vec<String>>) -> Result<VaultSelector, String> {
    let Some(list) = raw else {
        return Ok(VaultSelector::all());
    };
    let mut ids = Vec::with_capacity(list.len());
    for entry in list {
        let id = VaultId::new(entry).map_err(|err| err.to_string())?;
        ids.push(id);
    }
    Ok(VaultSelector::only(ids))
}
