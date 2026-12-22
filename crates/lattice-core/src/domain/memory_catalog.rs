//! Pure domain value objects for the global Memory Workspace catalog.
//!
//! Zero I/O, zero SQL, zero Tauri dependencies. Provides keyset cursors,
//! lifecycle/origin/scope filter enums, and typed bulk-mutation commands.

use crate::domain::knowledge_command::{KnowledgeKind, KnowledgeScope};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use thiserror::Error;

/// Default page size for Memory Workspace catalog browsing (protocol/UI budget).
pub const DEFAULT_MEMORY_CATALOG_PAGE_SIZE: u32 = 50;
/// Maximum page size per single IPC response (prevents oversized IPC payloads).
pub const MAX_MEMORY_CATALOG_PAGE_SIZE: u32 = 200;
/// Longest cursor accepted, in hex digits. A cursor holds one timestamp and one
/// memory id, both far shorter; the bound keeps a malformed one from the webview
/// from being decoded at whatever size it was sent.
const MAX_CURSOR_HEX_LEN: usize = 1024;
/// Bounded SQLite batch size for bulk mutations so large selections never hold
/// the write lock indefinitely or exceed SQLite parameter limits.
pub const MEMORY_BULK_TX_BATCH_SIZE: usize = 250;

/// Validation error for Memory Workspace catalog queries and cursors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryCatalogError {
    #[error("invalid memory catalog cursor")]
    InvalidCursor,
    #[error("unknown memory lifecycle filter '{0}'")]
    UnknownLifecycle(String),
    #[error("unknown memory origin '{0}'")]
    UnknownOrigin(String),
    #[error("unknown memory scope filter '{0}'")]
    UnknownScopeFilter(String),
    #[error("bulk action requires at least one memory id")]
    EmptySelection,
}

/// How a memory item entered Lattice's ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOriginKind {
    Manual,
    ChatExtracted,
    HubProposed,
    HubPulled,
}

impl MemoryOriginKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::ChatExtracted => "chat_extracted",
            Self::HubProposed => "hub_proposed",
            Self::HubPulled => "hub_pulled",
        }
    }
}

impl FromStr for MemoryOriginKind {
    type Err = MemoryCatalogError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "manual" => Ok(Self::Manual),
            "chat_extracted" => Ok(Self::ChatExtracted),
            "hub_proposed" => Ok(Self::HubProposed),
            "hub_pulled" => Ok(Self::HubPulled),
            other => Err(MemoryCatalogError::UnknownOrigin(other.to_owned())),
        }
    }
}

/// Lifecycle view facet in the Memory Workspace sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLifecycleFilter {
    #[default]
    Active,
    NeedsVerification,
    ExpiringSoon,
    Scheduled,
    Expired,
    Forgotten,
    Superseded,
    Archived,
    All,
}

impl MemoryLifecycleFilter {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::NeedsVerification => "needs_verification",
            Self::ExpiringSoon => "expiring_soon",
            Self::Scheduled => "scheduled",
            Self::Expired => "expired",
            Self::Forgotten => "forgotten",
            Self::Superseded => "superseded",
            Self::Archived => "archived",
            Self::All => "all",
        }
    }
}

impl FromStr for MemoryLifecycleFilter {
    type Err = MemoryCatalogError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "active" => Ok(Self::Active),
            "needs_verification" => Ok(Self::NeedsVerification),
            "expiring_soon" => Ok(Self::ExpiringSoon),
            "scheduled" => Ok(Self::Scheduled),
            "expired" => Ok(Self::Expired),
            "forgotten" => Ok(Self::Forgotten),
            "superseded" => Ok(Self::Superseded),
            "archived" => Ok(Self::Archived),
            "all" => Ok(Self::All),
            other => Err(MemoryCatalogError::UnknownLifecycle(other.to_owned())),
        }
    }
}

/// Scope filter facet in the Memory Workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScopeFilter {
    #[default]
    All,
    Personal,
    Space,
    Conversation,
    Folder,
    Course,
}

impl MemoryScopeFilter {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Personal => "personal",
            Self::Space => "space",
            Self::Conversation => "conversation",
            Self::Folder => "folder",
            Self::Course => "course",
        }
    }
}

impl FromStr for MemoryScopeFilter {
    type Err = MemoryCatalogError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "all" => Ok(Self::All),
            "personal" => Ok(Self::Personal),
            "space" => Ok(Self::Space),
            "conversation" => Ok(Self::Conversation),
            "folder" => Ok(Self::Folder),
            "course" => Ok(Self::Course),
            other => Err(MemoryCatalogError::UnknownScopeFilter(other.to_owned())),
        }
    }
}

/// Deterministic keyset cursor ordered by `(created_at DESC, id DESC)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryCatalogCursor {
    pub created_at: String,
    pub id: String,
}

impl MemoryCatalogCursor {
    /// Encodes `(created_at, id)` as a versioned opaque ASCII cursor (`m1:<hex>`).
    pub fn encode(&self) -> String {
        let mut raw = Vec::with_capacity(self.created_at.len() + self.id.len() + 1);
        raw.extend_from_slice(self.created_at.as_bytes());
        raw.push(0x1f);
        raw.extend_from_slice(self.id.as_bytes());
        let mut out = String::with_capacity(3 + raw.len() * 2);
        out.push_str("m1:");
        for byte in raw {
            use std::fmt::Write;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    /// Decodes a cursor produced by [`Self::encode`].
    pub fn decode(raw: &str) -> Result<Self, MemoryCatalogError> {
        let hex = raw
            .strip_prefix("m1:")
            .ok_or(MemoryCatalogError::InvalidCursor)?;
        if hex.is_empty() || !hex.len().is_multiple_of(2) || hex.len() > MAX_CURSOR_HEX_LEN {
            return Err(MemoryCatalogError::InvalidCursor);
        }
        let mut bytes = Vec::with_capacity(hex.len() / 2);
        let hex_bytes = hex.as_bytes();
        let mut i = 0;
        while i < hex_bytes.len() {
            let hi = hex_nibble(*hex_bytes.get(i).ok_or(MemoryCatalogError::InvalidCursor)?)
                .ok_or(MemoryCatalogError::InvalidCursor)?;
            let lo = hex_nibble(
                *hex_bytes
                    .get(i + 1)
                    .ok_or(MemoryCatalogError::InvalidCursor)?,
            )
            .ok_or(MemoryCatalogError::InvalidCursor)?;
            bytes.push((hi << 4) | lo);
            i += 2;
        }
        let decoded = String::from_utf8(bytes).map_err(|_| MemoryCatalogError::InvalidCursor)?;
        let (created_at, id) = decoded
            .split_once('\x1f')
            .ok_or(MemoryCatalogError::InvalidCursor)?;
        if created_at.is_empty() || id.is_empty() || id.contains('\x1f') {
            return Err(MemoryCatalogError::InvalidCursor);
        }
        Ok(Self {
            created_at: created_at.to_owned(),
            id: id.to_owned(),
        })
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Validated filter for querying the global memory catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryCatalogQuery {
    pub text: Option<String>,
    pub lifecycle: MemoryLifecycleFilter,
    pub scope: MemoryScopeFilter,
    pub space_id: Option<String>,
    pub kinds: Vec<KnowledgeKind>,
    pub origins: Vec<MemoryOriginKind>,
    pub cursor: Option<MemoryCatalogCursor>,
    pub page_size: u32,
}

impl Default for MemoryCatalogQuery {
    fn default() -> Self {
        Self {
            text: None,
            lifecycle: MemoryLifecycleFilter::Active,
            scope: MemoryScopeFilter::All,
            space_id: None,
            kinds: Vec::new(),
            origins: Vec::new(),
            cursor: None,
            page_size: DEFAULT_MEMORY_CATALOG_PAGE_SIZE,
        }
    }
}

/// Typed bulk action over a set of memory item IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum MemoryBulkAction {
    Verify,
    Forget,
    Restore,
    SetScope { scope: KnowledgeScope },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trips_and_rejects_malformed_inputs() {
        let cursor = MemoryCatalogCursor {
            created_at: "2026-12-20T12:34:56Z".into(),
            id: "mem_abc-123".into(),
        };
        let encoded = cursor.encode();
        assert!(encoded.starts_with("m1:"));
        assert_eq!(MemoryCatalogCursor::decode(&encoded).unwrap(), cursor);

        for bad in ["", "m2:abcd", "m1:", "m1:abc", "m1:zzzz", "m1:616263"] {
            assert!(
                MemoryCatalogCursor::decode(bad).is_err(),
                "expected err for {bad}"
            );
        }
    }

    #[test]
    fn filters_parse_all_variants() {
        for raw in [
            "active",
            "needs_verification",
            "expiring_soon",
            "scheduled",
            "expired",
            "forgotten",
            "superseded",
            "archived",
            "all",
        ] {
            assert_eq!(MemoryLifecycleFilter::from_str(raw).unwrap().as_str(), raw);
        }
        assert!(MemoryLifecycleFilter::from_str("bogus").is_err());

        for raw in ["manual", "chat_extracted", "hub_proposed", "hub_pulled"] {
            assert_eq!(MemoryOriginKind::from_str(raw).unwrap().as_str(), raw);
        }
        assert!(MemoryOriginKind::from_str("bogus").is_err());

        for raw in [
            "all",
            "personal",
            "space",
            "conversation",
            "folder",
            "course",
        ] {
            assert_eq!(MemoryScopeFilter::from_str(raw).unwrap().as_str(), raw);
        }
        assert!(MemoryScopeFilter::from_str("bogus").is_err());
    }
}
