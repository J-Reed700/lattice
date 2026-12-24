//! Stateless Streamable HTTP MCP transport for the Lattice memory hub.
//!
//! Exposes a crisp `axum` JSON-RPC 2.0 handler supporting MCP protocol revisions
//! `2025-06-18`, `2025-03-26`, and `2024-11-05`, backed by [`lattice_hub::Hub`].
//! Contains no business or authorization policy logic.

pub mod auth;
pub mod blobs;
pub mod jsonrpc;
pub mod protocol;
pub mod render;
pub mod schema;
pub mod security;
pub mod sync;
pub mod version;

pub use auth::{
    generate_bearer_token, hash_token, require_auth, AuthError, Authenticator, BearerTokens,
};
pub use protocol::{router, MAX_JSONRPC_BODY_BYTES, SERVER_NAME, SERVER_VERSION};
pub use security::{OriginHostPolicy, SecurityConfigError};
pub use sync::{
    WireFactScope, WireManifestEntry, WireManifestPage, WireMemorySyncEntry, WireMemorySyncPage,
    WireMemorySyncScopeSummary, WireProvenance, WireValidity, WireVaultSummary,
    WireWithdrawReceipt,
};
pub use version::{ProtocolVersion, MCP_PROTOCOL_VERSION_HEADER};
