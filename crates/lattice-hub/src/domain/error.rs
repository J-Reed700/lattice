//! Authorization denial, domain errors, and stable transport error codes.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::access::Capability;
use super::ids::VaultId;

/// Stable machine-readable error codes mapped at the transport boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Requested vault lies outside the caller's grant.
    ForbiddenVault,
    /// Caller lacks the required capability or read access.
    ForbiddenCapability,
    /// Resource does not exist (or exists only outside the caller's scope).
    NotFound,
    /// Pagination cursor could not be decoded or does not match this endpoint.
    InvalidCursor,
    /// Query arguments failed protocol validation.
    InvalidQuery,
    /// Operation exceeded the configured request deadline.
    TimedOut,
    /// Unexpected internal adapter error.
    InternalError,
}

impl ErrorCode {
    /// Canonical lowercase wire code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ForbiddenVault => "forbidden_vault",
            Self::ForbiddenCapability => "forbidden_capability",
            Self::NotFound => "not_found",
            Self::InvalidCursor => "invalid_cursor",
            Self::InvalidQuery => "invalid_query",
            Self::TimedOut => "timed_out",
            Self::InternalError => "internal_error",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Pure policy denial returned when a principal lacks permission for an action.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    /// Caller's grant does not include the action's required capability.
    #[error("missing capability: {0}")]
    MissingCapability(Capability),
    /// Caller is write-only (`read_ceiling` is `None`) and attempted a read action.
    #[error("read access is not granted for this client")]
    NoReadAccess,
    /// Caller explicitly requested a vault outside its grant.
    #[error("vault is outside client grant: {0}")]
    ForbiddenVault(VaultId),
}

impl Denied {
    /// Maps this denial to its stable wire error code.
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::MissingCapability(_) | Self::NoReadAccess => ErrorCode::ForbiddenCapability,
            Self::ForbiddenVault(_) => ErrorCode::ForbiddenVault,
        }
    }
}

/// Top-level error returned by hub ports, use cases, and the [`crate::Hub`] façade.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HubError {
    /// Policy denied the requested action or vault.
    #[error(transparent)]
    Denied(#[from] Denied),
    /// Target resource does not exist within the caller's effective scope.
    #[error("not found")]
    NotFound,
    /// Opaque pagination cursor was invalid or expired.
    #[error("invalid cursor")]
    InvalidCursor,
    /// Query arguments violated protocol validation rules.
    #[error("invalid query: {0}")]
    InvalidQuery(String),
    /// Operation exceeded the hub's request timeout.
    #[error("request timed out")]
    TimedOut,
    /// Adapter or storage failure.
    #[error("internal hub error: {0}")]
    Internal(String),
}

impl HubError {
    /// Maps this error to its stable wire error code.
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::Denied(denied) => denied.code(),
            Self::NotFound => ErrorCode::NotFound,
            Self::InvalidCursor => ErrorCode::InvalidCursor,
            Self::InvalidQuery(_) => ErrorCode::InvalidQuery,
            Self::TimedOut => ErrorCode::TimedOut,
            Self::Internal(_) => ErrorCode::InternalError,
        }
    }
}

/// Convenience result alias for hub operations.
pub type HubResult<T> = Result<T, HubError>;
