//! Unified corpus source identity, browsing semantics, and capability flags.
//!
//! Pure domain primitives shared across all corpus providers (`library`,
//! `explorer`, and future providers) with zero I/O or application coupling.

use crate::shared::{AppError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::str::FromStr;

/// Protocol identifier length bound for URL- and query-safe opaque source IDs.
///
/// Format constraint (not a data-volume cap): `<provider>:<opaque_key>` is
/// carried in route URLs, query parameters, and React Query cache keys.
pub const MAX_SOURCE_ID_LEN: usize = 128;

/// Number of leading SHA-256 bytes (128 bits = 32 lowercase hex chars) used for
/// deterministic local-folder source keys.
const CANONICAL_ROOT_HASH_BYTES: usize = 16;

fn is_valid_provider(provider: &str) -> bool {
    !provider.is_empty()
        && provider
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn is_valid_opaque_key(key: &str) -> bool {
    !key.is_empty()
        && key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

fn validate_parts(provider: &str, key: &str) -> Result<()> {
    if !is_valid_provider(provider) {
        return Err(AppError::InvalidInput(format!(
            "Invalid corpus source provider '{provider}': must match [a-z0-9-]+"
        )));
    }
    if !is_valid_opaque_key(key) {
        return Err(AppError::InvalidInput(format!(
            "Invalid corpus source key '{key}': must match [a-z0-9_-]+"
        )));
    }
    let total_len = provider.len().saturating_add(1).saturating_add(key.len());
    if total_len > MAX_SOURCE_ID_LEN {
        return Err(AppError::InvalidInput(format!(
            "Corpus source ID exceeds maximum length of {MAX_SOURCE_ID_LEN} characters"
        )));
    }
    Ok(())
}

/// Stable, opaque identifier for a corpus source: `<provider>:<opaque_key>`.
///
/// Frontends never parse filesystem paths from this ID; providers resolve keys
/// exclusively against their authoritative registries.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, specta::Type)]
#[serde(transparent)]
pub struct CorpusSourceId(String);

impl CorpusSourceId {
    /// Construct a validated `<provider>:<opaque_key>` identifier.
    pub fn new(provider: &str, key: &str) -> Result<Self> {
        validate_parts(provider, key)?;
        Ok(Self(format!("{provider}:{key}")))
    }

    /// Parse and validate an existing `<provider>:<opaque_key>` string.
    pub fn parse(raw: &str) -> Result<Self> {
        let Some((provider, key)) = raw.split_once(':') else {
            return Err(AppError::InvalidInput(format!(
                "Invalid corpus source ID '{raw}': expected '<provider>:<key>'"
            )));
        };
        Self::new(provider, key)
    }

    /// Deterministically derive a source ID from a provider name and canonical
    /// root path using the first 128 bits (32 lowercase hex chars) of SHA-256.
    pub fn try_from_canonical_root(provider: &str, canonical_root: &str) -> Result<Self> {
        let digest = Sha256::digest(canonical_root.as_bytes());
        let mut key = String::with_capacity(CANONICAL_ROOT_HASH_BYTES * 2);
        for byte in digest.iter().take(CANONICAL_ROOT_HASH_BYTES) {
            use fmt::Write as _;
            let _ = write!(&mut key, "{byte:02x}");
        }
        Self::new(provider, &key)
    }

    /// Deterministically derive a source ID for a known-valid provider name
    /// (such as `"explorer"` or `"library"`) and canonical root path.
    ///
    /// Invalid provider characters are normalized (falling back to `"source"`
    /// if empty) so production callers never panic while upholding the
    /// `<provider>:<opaque_key>` invariant. Use [`Self::try_from_canonical_root`]
    /// when validating untrusted provider names.
    pub fn from_canonical_root(provider: &str, canonical_root: &str) -> Self {
        if let Ok(id) = Self::try_from_canonical_root(provider, canonical_root) {
            return id;
        }
        debug_assert!(
            is_valid_provider(provider),
            "corpus provider identifier must match [a-z0-9-]+"
        );
        let max_provider_len = MAX_SOURCE_ID_LEN.saturating_sub(CANONICAL_ROOT_HASH_BYTES * 2 + 1);
        let sanitized: String = provider
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .filter(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            .take(max_provider_len)
            .map(char::from)
            .collect();
        let fallback_provider = if sanitized.is_empty() {
            "source"
        } else {
            sanitized.as_str()
        };
        let digest = Sha256::digest(canonical_root.as_bytes());
        let mut key = String::with_capacity(CANONICAL_ROOT_HASH_BYTES * 2);
        for byte in digest.iter().take(CANONICAL_ROOT_HASH_BYTES) {
            use fmt::Write as _;
            let _ = write!(&mut key, "{byte:02x}");
        }
        Self(format!("{fallback_provider}:{key}"))
    }

    /// The provider segment before `:`.
    pub fn provider(&self) -> &str {
        self.0
            .split_once(':')
            .map_or("", |(provider, _)| provider)
    }

    /// The opaque key segment after `:`.
    pub fn key(&self) -> &str {
        self.0.split_once(':').map_or("", |(_, key)| key)
    }

    /// The full `<provider>:<opaque_key>` string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for CorpusSourceId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CorpusSourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for CorpusSourceId {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl<'de> Deserialize<'de> for CorpusSourceId {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Kind of entry within a corpus source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CorpusEntryKind {
    Directory,
    File,
}

/// Listing presentation mode for `list_entries`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum CorpusListMode {
    #[default]
    Flat,
    Directory,
}

/// Sort field for corpus entry listings.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum CorpusSortField {
    #[default]
    Path,
    Name,
    Modified,
    Size,
}

/// Sort direction for corpus entry listings.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum CorpusSortOrder {
    #[default]
    Asc,
    Desc,
}

/// Indexing readiness state of a corpus source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CorpusIndexState {
    Indexed,
    Indexing,
    Partial,
    NotIndexed,
    Refused,
    Error,
}

/// How a search hit was matched within a corpus source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CorpusSearchMatchKind {
    Hybrid,
    Lexical,
    Path,
}

/// Capability flags honestly advertising what operations a corpus source supports.
///
/// Consumers gate UI actions and retrieval inclusion strictly off these flags
/// rather than branching on provider names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusCapabilities {
    /// Supports `list_entries` (Flat & Directory).
    pub browseable: bool,
    /// Supports `read_entry` / `read_entry_bytes`.
    pub readable: bool,
    /// Supports `search_source`.
    pub searchable: bool,
    /// True ONLY for Library sources; false for Explorer (enforces vault isolation).
    pub in_vault_search: bool,
    /// True for real local directories (both Library local folders & Explorer folders).
    pub open_in_explorer: bool,
    /// True when `reveal_entry` is supported.
    pub reveal_in_file_manager: bool,
    /// True for Library sources, false for Explorer.
    pub supports_collections: bool,
    /// True for Library sources, false for Explorer.
    pub supports_spaces: bool,
    /// True for Library sources, false for Explorer.
    pub supports_neighborhood: bool,
    /// True for Library vault sources carrying web items, false for Explorer.
    pub has_web_items: bool,
    /// False for Explorer (edit/rename stays in Explorer).
    pub renamable: bool,
    /// False for Explorer (destructive ops stay in Explorer).
    pub deletable: bool,
}

impl CorpusCapabilities {
    /// Capability profile for an Explorer folder corpus source.
    pub const fn explorer(exists: bool) -> Self {
        Self {
            browseable: true,
            readable: true,
            searchable: true,
            in_vault_search: false,
            open_in_explorer: exists,
            reveal_in_file_manager: exists,
            supports_collections: false,
            supports_spaces: false,
            supports_neighborhood: false,
            has_web_items: false,
            renamable: false,
            deletable: false,
        }
    }

    /// Capability profile for a Library watched-folder corpus source.
    pub const fn library_folder(is_user_local_folder: bool, exists: bool) -> Self {
        Self {
            browseable: true,
            readable: true,
            searchable: true,
            in_vault_search: true,
            open_in_explorer: is_user_local_folder && exists,
            reveal_in_file_manager: exists,
            supports_collections: true,
            supports_spaces: true,
            supports_neighborhood: true,
            has_web_items: false,
            renamable: true,
            deletable: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_id_accepts_valid_provider_and_key() {
        let id = CorpusSourceId::new("explorer", "9f86d081884c7d659a2feaa0c55ad015").unwrap();
        assert_eq!(id.provider(), "explorer");
        assert_eq!(id.key(), "9f86d081884c7d659a2feaa0c55ad015");
        assert_eq!(id.as_str(), "explorer:9f86d081884c7d659a2feaa0c55ad015");
        assert_eq!(
            CorpusSourceId::parse(id.as_str()).unwrap(),
            id
        );

        let hyphenated = CorpusSourceId::new("git-repo", "abc_123-xyz").unwrap();
        assert_eq!(hyphenated.provider(), "git-repo");
        assert_eq!(hyphenated.key(), "abc_123-xyz");
    }

    #[test]
    fn source_id_rejects_malformed_inputs() {
        for bad in [
            "",
            "explorer",
            ":abc",
            "explorer:",
            "Explorer:abc",
            "explorer:ABC",
            "exp_lorer:abc",
            "explorer:a/b",
            "explorer:../etc",
            "explorer:a:b",
            "explorer:a b",
            "explorer:a.b",
        ] {
            assert!(
                CorpusSourceId::parse(bad).is_err(),
                "expected invalid source id: {bad:?}"
            );
        }
    }

    #[test]
    fn source_id_enforces_max_length_boundary() {
        let provider = "explorer";
        let max_key_len = MAX_SOURCE_ID_LEN - provider.len() - 1;
        let ok_key = "a".repeat(max_key_len);
        assert!(CorpusSourceId::new(provider, &ok_key).is_ok());

        let too_long_key = "a".repeat(max_key_len + 1);
        assert!(CorpusSourceId::new(provider, &too_long_key).is_err());
    }

    #[test]
    fn from_canonical_root_is_deterministic_128_bit_sha256_hex() {
        // SHA-256("test") = 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08
        let id = CorpusSourceId::from_canonical_root("explorer", "test");
        assert_eq!(id.provider(), "explorer");
        assert_eq!(id.key(), "9f86d081884c7d659a2feaa0c55ad015");
        assert_eq!(id.key().len(), 32);

        let same = CorpusSourceId::from_canonical_root("explorer", "test");
        assert_eq!(id, same);

        let other_provider = CorpusSourceId::from_canonical_root("library", "test");
        assert_ne!(id, other_provider);
        assert_eq!(other_provider.key(), id.key());

        let other_root = CorpusSourceId::from_canonical_root("explorer", "/Users/dev/project");
        assert_ne!(id, other_root);
    }

    #[test]
    fn source_id_serde_is_transparent_and_validates_on_deserialize() {
        let id = CorpusSourceId::from_canonical_root("library", "/tmp/notes");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{}\"", id.as_str()));

        let roundtrip: CorpusSourceId = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, id);

        assert!(serde_json::from_str::<CorpusSourceId>("\"../escape\"").is_err());
        assert!(serde_json::from_str::<CorpusSourceId>("\"explorer:bad/path\"").is_err());
    }

    #[test]
    fn capability_invariants_isolate_explorer_from_library_vault() {
        let explorer = CorpusCapabilities::explorer(true);
        assert!(explorer.browseable);
        assert!(explorer.readable);
        assert!(explorer.searchable);
        assert!(!explorer.in_vault_search);
        assert!(explorer.open_in_explorer);
        assert!(explorer.reveal_in_file_manager);
        assert!(!explorer.supports_collections);
        assert!(!explorer.supports_spaces);
        assert!(!explorer.supports_neighborhood);
        assert!(!explorer.has_web_items);
        assert!(!explorer.renamable);
        assert!(!explorer.deletable);

        let missing_explorer = CorpusCapabilities::explorer(false);
        assert!(!missing_explorer.open_in_explorer);
        assert!(!missing_explorer.reveal_in_file_manager);

        let user_library = CorpusCapabilities::library_folder(true, true);
        assert!(user_library.in_vault_search);
        assert!(user_library.open_in_explorer);
        assert!(user_library.reveal_in_file_manager);
        assert!(user_library.supports_collections);
        assert!(user_library.supports_spaces);
        assert!(user_library.supports_neighborhood);

        let internal_library = CorpusCapabilities::library_folder(false, true);
        assert!(internal_library.in_vault_search);
        assert!(!internal_library.open_in_explorer);
    }

    #[test]
    fn wire_camel_case_serialization_matches_contract() {
        assert_eq!(
            serde_json::to_string(&CorpusIndexState::NotIndexed).unwrap(),
            "\"notIndexed\""
        );
        assert_eq!(
            serde_json::to_string(&CorpusSearchMatchKind::Hybrid).unwrap(),
            "\"hybrid\""
        );
        let value = serde_json::to_value(CorpusCapabilities::explorer(true)).unwrap();
        assert_eq!(value["inVaultSearch"], serde_json::json!(false));
        assert_eq!(value["openInExplorer"], serde_json::json!(true));
        assert_eq!(value["revealInFileManager"], serde_json::json!(true));
        assert_eq!(value["supportsCollections"], serde_json::json!(false));
        assert_eq!(value["supportsSpaces"], serde_json::json!(false));
        assert_eq!(value["supportsNeighborhood"], serde_json::json!(false));
        assert_eq!(value["hasWebItems"], serde_json::json!(false));
    }
}
