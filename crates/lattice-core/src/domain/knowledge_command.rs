//! Typed domain representation of user/hub knowledge ledger commands.
//!
//! Decouples the Memory Hub write path from `KnowledgeRequestDto`'s stringly
//! typed IPC fields (`action`, `kind`, `scope`). Existing IPC payloads convert
//! into [`KnowledgeCommand`] via `TryFrom<KnowledgeRequestDto>`.

use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

/// Error returned when converting raw IPC/persisted strings into a typed
/// [`KnowledgeCommand`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KnowledgeCommandError {
    #[error("unknown knowledge action '{0}'")]
    UnknownAction(String),
    #[error("unknown knowledge kind '{0}'")]
    UnknownKind(String),
    #[error("unknown knowledge scope '{0}'")]
    UnknownScope(String),
    #[error("missing required field '{0}'")]
    MissingField(&'static str),
    #[error("invalid field '{field}': {reason}")]
    InvalidField { field: &'static str, reason: String },
}

/// Memory item kinds matching `conversation_memory_items.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeKind {
    UserFact,
    Preference,
    Constraint,
    Goal,
    Decision,
    OpenQuestion,
    EstablishedFact,
    UnresolvedChange,
}

impl KnowledgeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserFact => "user_fact",
            Self::Preference => "preference",
            Self::Constraint => "constraint",
            Self::Goal => "goal",
            Self::Decision => "decision",
            Self::OpenQuestion => "open_question",
            Self::EstablishedFact => "established_fact",
            Self::UnresolvedChange => "unresolved_change",
        }
    }

    /// Returns `true` for the six kinds directly writable via the manual UI IPC path.
    pub const fn is_user_writable(self) -> bool {
        !matches!(self, Self::EstablishedFact | Self::UnresolvedChange)
    }
}

impl FromStr for KnowledgeKind {
    type Err = KnowledgeCommandError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "user_fact" => Ok(Self::UserFact),
            "preference" => Ok(Self::Preference),
            "constraint" => Ok(Self::Constraint),
            "goal" => Ok(Self::Goal),
            "decision" => Ok(Self::Decision),
            "open_question" => Ok(Self::OpenQuestion),
            "established_fact" => Ok(Self::EstablishedFact),
            "unresolved_change" => Ok(Self::UnresolvedChange),
            other => Err(KnowledgeCommandError::UnknownKind(other.to_owned())),
        }
    }
}

/// Typed visibility scope for a knowledge item.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum KnowledgeScope {
    /// Scoped strictly to its source conversation.
    Conversation,
    /// Inherit the source conversation's pool (`pool` IPC value).
    Pool,
    /// Shared with a specific space/vault ID (`conversation_memory_attributes.scope_kind = 'space'`).
    Space(String),
    /// Shared across all non-restricted conversations (`scope_kind = 'personal'`).
    Personal,
}

impl KnowledgeScope {
    /// Parses the legacy IPC scope string (`conversation`, `pool`, `personal`).
    pub fn from_ipc_str(raw: &str) -> Result<Self, KnowledgeCommandError> {
        match raw.trim() {
            "conversation" => Ok(Self::Conversation),
            "pool" => Ok(Self::Pool),
            "personal" => Ok(Self::Personal),
            other => Err(KnowledgeCommandError::UnknownScope(other.to_owned())),
        }
    }
}

/// Typed command over the `conversation_memory_items` ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum KnowledgeCommand {
    /// List ledger items visible from `conversation_id`.
    List {
        conversation_id: String,
        offset: Option<i64>,
    },
    /// Insert a new user- or hub-authored memory item with exact text evidence.
    Remember {
        text: String,
        kind: KnowledgeKind,
        scope: KnowledgeScope,
        valid_from: Option<String>,
        valid_until: Option<String>,
    },
    /// Supersede an active memory item with corrected statement text.
    Correct {
        memory_id: String,
        text: String,
        valid_from: Option<String>,
        valid_until: Option<String>,
    },
    /// Change an existing item's sharing scope.
    SetScope {
        memory_id: String,
        scope: KnowledgeScope,
    },
    /// Mark an active item as forgotten and suppress its assertion span.
    Forget { memory_id: String },
    /// Restore a previously forgotten memory item back to active state and
    /// remove its assertion suppressions.
    Restore { memory_id: String },
    /// Stamp `verified_at` on an existing item.
    Verify { memory_id: String },
    /// Update temporal validity bounds on an existing item.
    SetDates {
        memory_id: String,
        valid_from: Option<String>,
        valid_until: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_kind_round_trips_all_ledger_kinds() {
        for kind in [
            KnowledgeKind::UserFact,
            KnowledgeKind::Preference,
            KnowledgeKind::Constraint,
            KnowledgeKind::Goal,
            KnowledgeKind::Decision,
            KnowledgeKind::OpenQuestion,
            KnowledgeKind::EstablishedFact,
            KnowledgeKind::UnresolvedChange,
        ] {
            assert_eq!(KnowledgeKind::from_str(kind.as_str()).unwrap(), kind);
        }
        assert!(!KnowledgeKind::EstablishedFact.is_user_writable());
        assert!(!KnowledgeKind::UnresolvedChange.is_user_writable());
        assert!(KnowledgeKind::Decision.is_user_writable());
        assert!(KnowledgeKind::from_str("unknown").is_err());
    }

    #[test]
    fn knowledge_scope_rejects_unknown_ipc_values() {
        assert_eq!(
            KnowledgeScope::from_ipc_str("conversation").unwrap(),
            KnowledgeScope::Conversation
        );
        assert_eq!(
            KnowledgeScope::from_ipc_str("pool").unwrap(),
            KnowledgeScope::Pool
        );
        assert_eq!(
            KnowledgeScope::from_ipc_str("personal").unwrap(),
            KnowledgeScope::Personal
        );
        assert!(KnowledgeScope::from_ipc_str("world").is_err());
    }
}
