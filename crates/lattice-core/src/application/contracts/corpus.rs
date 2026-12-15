//! Wire-compatible application contracts for the unified `CorpusSource` surface.
//!
//! Every DTO derives `specta::Type` and serializes in `camelCase` so TypeScript
//! bindings stay in exact lockstep with Rust providers.

use crate::domain::corpus::{
    CorpusCapabilities, CorpusEntryKind, CorpusIndexState, CorpusListMode, CorpusSearchMatchKind,
    CorpusSourceId,
};
use serde::{Deserialize, Serialize};

/// Indexing status summary for a corpus source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusIndexSummaryDto {
    pub state: CorpusIndexState,
    pub files_total: u32,
    pub files_indexed: u32,
    pub passages_total: u32,
    pub passages_embedded: u32,
    pub eta_seconds: Option<u32>,
    pub message: Option<String>,
}

/// A browsable, readable, searchable corpus source exposed by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusSourceDto {
    pub id: CorpusSourceId,
    /// Open provider identifier (e.g. `"library"`, `"explorer"`).
    pub provider: String,
    /// Display name (custom Explorer rename or folder basename).
    pub name: String,
    /// Human-readable path for subtitles and tooltips.
    pub display_path: String,
    /// Canonical filesystem path ONLY when `open_in_explorer` or
    /// `reveal_in_file_manager` is true; `None` for virtual/internal sources.
    pub root_path: Option<String>,
    pub exists: bool,
    pub pinned: bool,
    pub entry_count: u64,
    /// RFC 3339 timestamp of the latest activity (open, scan, or index).
    pub last_activity_at: Option<String>,
    pub index_status: CorpusIndexSummaryDto,
    pub capabilities: CorpusCapabilities,
}

/// Non-fatal failure reported by one corpus catalog provider while other
/// providers succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusProviderErrorDto {
    pub provider: String,
    pub message: String,
}

/// Aggregated result of listing corpus sources across all registered providers,
/// including any degraded/failing provider diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusSourceListDto {
    pub sources: Vec<CorpusSourceDto>,
    pub provider_errors: Vec<CorpusProviderErrorDto>,
}

/// One file or directory row returned from `list_entries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusEntryDto {
    pub source_id: CorpusSourceId,
    /// Relative `/`-separated path under the source root.
    pub path: String,
    pub name: String,
    pub kind: CorpusEntryKind,
    pub size_bytes: Option<u64>,
    /// RFC 3339 last-modified timestamp.
    pub modified_at: Option<String>,
    pub language: Option<String>,
    pub extension: Option<String>,
    /// For directory rows: recursive indexed file count.
    pub child_count: Option<u64>,
    /// Index embedding coverage hint.
    pub embedded: Option<bool>,
}

/// Request parameters for keyset-paginated entry listing.
///
/// `page_size` is a per-page batch size (default `200`, never a total-item
/// ceiling); callers follow `next_cursor` to traverse arbitrarily large corpora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusListRequestDto {
    pub source_id: CorpusSourceId,
    pub parent_path: String,
    pub mode: CorpusListMode,
    pub query: Option<String>,
    pub extension: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

/// One page of entries returned from `list_entries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusEntryPageDto {
    pub source_id: CorpusSourceId,
    pub parent_path: String,
    pub entries: Vec<CorpusEntryDto>,
    pub next_cursor: Option<String>,
    pub total_estimate: Option<u64>,
}

/// Text/metadata payload returned from `read_entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusEntryContentDto {
    pub source_id: CorpusSourceId,
    pub path: String,
    pub name: String,
    pub mime_type: String,
    pub language: Option<String>,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
    pub text: Option<String>,
    pub line_count: Option<u32>,
    pub binary: bool,
    pub too_large: bool,
    /// Maximum inline text size in bytes enforced by the provider before
    /// returning `too_large = true` (e.g. 2 MiB for Explorer).
    pub max_text_bytes: Option<u64>,
    pub root_path: Option<String>,
}

/// Request parameters for searching inside one corpus source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusSearchRequestDto {
    pub source_id: CorpusSourceId,
    pub query: String,
    pub path_prefix: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

/// One ranked match returned from `search_source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusSearchHitDto {
    pub source_id: CorpusSourceId,
    pub path: String,
    pub name: String,
    pub language: Option<String>,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub snippet: String,
    pub score: f32,
    pub match_kind: CorpusSearchMatchKind,
}

/// One page of search hits returned from `search_source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorpusSearchPageDto {
    pub source_id: CorpusSourceId,
    pub hits: Vec<CorpusSearchHitDto>,
    pub next_cursor: Option<String>,
    pub index_state: CorpusIndexState,
    /// True only when ranked search stopped at the physical candidate buffer
    /// guard (`MAX_SEARCH_TOP_K`) while additional matches remained.
    pub truncated: bool,
}
