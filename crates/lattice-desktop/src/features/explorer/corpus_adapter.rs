//! Explorer provider adapter for the unified `CorpusSource` ports.
//!
//! Exposes folders registered in `explorer_folders` (and their per-folder
//! `passage_index` stores) behind `lattice-core`'s segregated corpus traits:
//! - Resolves source IDs strictly against `explorer_folders` (arbitrary paths
//!   cannot resolve).
//! - Enforces canonical symlink containment through `Scope::open_path` +
//!   `Scope::resolve_exact` without widening `AllowedRoots` or `asset://`.
//! - Leaves `in_vault_search = false` so Explorer indexes never leak into
//!   Library-wide search or RAG.
//! - Searches closed folders via read-only `passage_index::registry` FTS5
//!   without closing or hijacking the currently open Explorer folder.

use super::folders;
use super::fs;
use super::index::dto::{FolderIndexSummaryDto, FolderIndexSummaryState};
use super::index::manager::FolderIndexManager;
use super::index::search::join_relative;
use super::repository::{self, FolderRow};
use crate::infrastructure::passage_index::chunking::lines as chunker;
use crate::infrastructure::passage_index::registry::{self, IndexedDocumentRow};
use crate::infrastructure::services::memory_admission::{
    check_read_bytes_admission, MemoryOperation, MemoryProbe, SysinfoMemoryProbe,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryDto, CorpusEntryPageDto, CorpusIndexSummaryDto,
    CorpusListRequestDto, CorpusSearchHitDto, CorpusSearchPageDto, CorpusSearchRequestDto,
    CorpusSourceDto,
};
use lattice_core::application::ports::corpus::{
    CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort, CorpusSearchPort,
};
use lattice_core::application::ports::FileSystemPort;
use lattice_core::domain::corpus::{
    CorpusCapabilities, CorpusEntryKind, CorpusIndexState, CorpusListMode, CorpusSearchMatchKind,
    CorpusSourceId,
};
use lattice_core::domain::value_objects::file_type::FileFormat;
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::path_safety::reject_parent_components;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Provider identifier for Explorer folder corpus sources.
pub const PROVIDER_ID: &str = "explorer";

/// Default batch size for keyset-paginated entry listings (never a total cap).
const DEFAULT_LIST_PAGE_SIZE: u32 = 200;

/// Default batch size for search result pages (never a total cap).
const DEFAULT_SEARCH_PAGE_SIZE: u32 = 50;

/// Upper bound on a single IPC page request to guard against OOM/DoS from
/// unbounded `page_size` values (e.g. `u32::MAX`). Callers still traverse
/// arbitrarily large corpora by following `next_cursor`.
const MAX_PAGE_SIZE: u32 = 1_000;

/// Upper bound on the in-memory ranked `top_k` candidate buffer requested from
/// hybrid folder search so crafted search cursors cannot exhaust process memory.
const MAX_SEARCH_TOP_K: usize = 10_000;

/// Corpus source adapter backed by Explorer's `explorer_folders` table and
/// per-folder `passage_index` directories.
pub struct ExplorerCorpusAdapter {
    db: Database,
    manager: Arc<FolderIndexManager>,
    file_system: Arc<dyn FileSystemPort>,
    memory_probe: Arc<dyn MemoryProbe>,
    max_search_top_k: usize,
}

impl ExplorerCorpusAdapter {
    pub fn new(
        db: Database,
        manager: Arc<FolderIndexManager>,
        file_system: Arc<dyn FileSystemPort>,
    ) -> Self {
        Self {
            db,
            manager,
            file_system,
            memory_probe: Arc::new(SysinfoMemoryProbe),
            max_search_top_k: MAX_SEARCH_TOP_K,
        }
    }

    /// Override the OS memory probe (for deterministic admission testing).
    #[must_use]
    pub fn with_memory_probe(mut self, memory_probe: Arc<dyn MemoryProbe>) -> Self {
        self.memory_probe = memory_probe;
        self
    }

    /// Override the ranked-search candidate buffer guard (for deterministic
    /// truncation testing without indexing `MAX_SEARCH_TOP_K` passages).
    #[cfg(test)]
    #[must_use]
    pub fn with_max_search_top_k(mut self, max_search_top_k: usize) -> Self {
        self.max_search_top_k = max_search_top_k;
        self
    }

    async fn resolve_folder(&self, source_id: &CorpusSourceId) -> Result<FolderRow> {
        if source_id.provider() != PROVIDER_ID {
            return Err(AppError::NotFound(format!(
                "Explorer corpus source not found: {source_id}"
            )));
        }
        let rows = repository::list_folders(&self.db).await?;
        rows.into_iter()
            .find(|row| CorpusSourceId::from_canonical_root(PROVIDER_ID, &row.root) == *source_id)
            .ok_or_else(|| {
                AppError::NotFound(format!("Explorer corpus source not found: {source_id}"))
            })
    }

    async fn folder_index_state(&self, root: &Path) -> CorpusIndexState {
        let indexes = self.manager.index_dirs().await;
        self.manager
            .summaries(&[root.to_path_buf()], &indexes)
            .await
            .into_iter()
            .next()
            .map_or(CorpusIndexState::NotIndexed, |summary| {
                map_index_state(summary.state)
            })
    }
}

fn map_index_state(state: FolderIndexSummaryState) -> CorpusIndexState {
    match state {
        FolderIndexSummaryState::Indexed => CorpusIndexState::Indexed,
        FolderIndexSummaryState::Indexing => CorpusIndexState::Indexing,
        FolderIndexSummaryState::Partial => CorpusIndexState::Partial,
        FolderIndexSummaryState::NotIndexed => CorpusIndexState::NotIndexed,
        FolderIndexSummaryState::Refused => CorpusIndexState::Refused,
        FolderIndexSummaryState::Error => CorpusIndexState::Error,
    }
}

fn map_index_summary(summary: FolderIndexSummaryDto) -> CorpusIndexSummaryDto {
    CorpusIndexSummaryDto {
        state: map_index_state(summary.state),
        files_total: summary.files_total,
        files_indexed: summary.files_indexed,
        passages_total: summary.passages_total,
        passages_embedded: summary.passages_embedded,
        eta_seconds: summary.eta_seconds,
        message: summary.message,
    }
}

/// Parses an Explorer passage-index stamp (`"{size}:{mtime_nanos}"`) without
/// calling `stat()` on disk.
fn parse_stamp(stamp: &str) -> (Option<u64>, Option<String>) {
    let Some((size_str, mtime_str)) = stamp.split_once(':') else {
        return (None, None);
    };
    let size_bytes = size_str.parse::<u64>().ok();
    let modified_at = mtime_str
        .parse::<i64>()
        .ok()
        .filter(|&nanos| nanos > 0)
        .map(|nanos| {
            DateTime::<Utc>::from_timestamp_nanos(nanos).to_rfc3339_opts(SecondsFormat::Secs, true)
        });
    (size_bytes, modified_at)
}

fn normalize_relative_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "/" {
        return Ok(String::new());
    }
    reject_parent_components(Path::new(trimmed))
        .map_err(|reason| AppError::PermissionDenied(format!("A path {reason}: {raw}")))?;
    let mut parts = Vec::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir | Component::ParentDir => {}
            Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::PermissionDenied(format!(
                    "Corpus paths must be relative to the source root: {raw}"
                )));
            }
        }
    }
    Ok(parts.join("/"))
}

fn strip_offset(offset: &str, key: &str) -> Option<String> {
    if offset.is_empty() {
        return Some(key.to_string());
    }
    key.strip_prefix(offset)?
        .strip_prefix('/')
        .map(str::to_string)
}

fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn extension_of(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn entry_from_row(
    source_id: &CorpusSourceId,
    offset: &str,
    row: IndexedDocumentRow,
) -> Option<CorpusEntryDto> {
    let path = strip_offset(offset, &row.key)?;
    let name = basename(&path);
    let (size_bytes, modified_at) = parse_stamp(&row.stamp);
    let language = language_for(&path);
    let extension = extension_of(&path);
    Some(CorpusEntryDto {
        source_id: source_id.clone(),
        path,
        name,
        kind: CorpusEntryKind::File,
        size_bytes,
        modified_at,
        language,
        extension,
        child_count: None,
        embedded: Some(row.embedded),
    })
}

fn map_directory_cursor_in(offset: &str, cursor: Option<&str>) -> Option<String> {
    let cursor = cursor?;
    if offset.is_empty() {
        return Some(cursor.to_string());
    }
    if let Some(rel_key) = cursor.strip_prefix("f:") {
        if rel_key.is_empty() {
            return Some("f:".to_string());
        }
        return Some(format!("f:{}", join_relative(offset, rel_key)));
    }
    Some(cursor.to_string())
}

fn map_directory_cursor_out(offset: &str, cursor: Option<String>) -> Option<String> {
    let cursor = cursor?;
    if offset.is_empty() {
        return Some(cursor);
    }
    if let Some(index_key) = cursor.strip_prefix("f:") {
        if index_key.is_empty() {
            return Some("f:".to_string());
        }
        return strip_offset(offset, index_key).map(|rel| format!("f:{rel}"));
    }
    Some(cursor)
}

/// Capability profile for an Explorer folder corpus source.
const fn explorer_capabilities(exists: bool) -> CorpusCapabilities {
    CorpusCapabilities {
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

/// Page-independent monotonic mapping from SQLite FTS5 `bm25` (where more
/// negative values are better matches) to `(0, 1]`/`[0, 1]` so scores never
/// jump or re-normalize across page slices.
fn stable_bm25_score(bm25: f64) -> f32 {
    let raw = (-bm25).max(0.0);
    if !raw.is_finite() {
        1.0
    } else {
        (raw / (1.0 + raw)) as f32
    }
}

fn cmp_search_hits(a: &CorpusSearchHitDto, b: &CorpusSearchHitDto) -> std::cmp::Ordering {
    b.score
        .total_cmp(&a.score)
        .then_with(|| a.path.cmp(&b.path))
        .then_with(|| a.start_line.cmp(&b.start_line))
        .then_with(|| a.end_line.cmp(&b.end_line))
}

enum SearchCursor<'a> {
    Content(u32),
    Path(Option<&'a str>),
}

fn parse_search_cursor(cursor: Option<&str>) -> Result<SearchCursor<'_>> {
    match cursor {
        None => Ok(SearchCursor::Content(0)),
        Some(raw) => {
            if let Some(rest) = raw.strip_prefix("c:") {
                let offset = rest
                    .parse::<u32>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                Ok(SearchCursor::Content(offset))
            } else if let Some(rel_key) = raw.strip_prefix("p:") {
                let key = (!rel_key.is_empty()).then_some(rel_key);
                Ok(SearchCursor::Path(key))
            } else if let Ok(offset) = raw.parse::<u32>() {
                Ok(SearchCursor::Content(offset))
            } else {
                Err(AppError::InvalidInput(format!(
                    "Invalid search cursor: {raw}"
                )))
            }
        }
    }
}

fn map_path_cursor_in(offset: &str, rel_key: Option<&str>) -> Option<String> {
    let rel_key = rel_key?;
    if offset.is_empty() {
        Some(rel_key.to_string())
    } else {
        Some(join_relative(offset, rel_key))
    }
}

fn map_path_cursor_out(offset: &str, cursor: Option<String>) -> Option<String> {
    let key = cursor?;
    strip_offset(offset, &key).map(|rel| format!("p:{rel}"))
}

fn path_hit(source_id: &CorpusSourceId, path: String) -> CorpusSearchHitDto {
    let name = basename(&path);
    let language = language_for(&path);
    CorpusSearchHitDto {
        source_id: source_id.clone(),
        path: path.clone(),
        name,
        language,
        start_line: None,
        end_line: None,
        snippet: path,
        score: 0.5,
        match_kind: CorpusSearchMatchKind::Path,
    }
}

#[async_trait]
impl CorpusCatalogPort for ExplorerCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn list_sources(&self) -> Result<Vec<CorpusSourceDto>> {
        let listed = folders::list(&self.db, &self.manager).await?;
        Ok(listed
            .folders
            .into_iter()
            .map(|folder| {
                let id = CorpusSourceId::from_canonical_root(PROVIDER_ID, &folder.root);
                let exists = folder.exists;
                let entry_count = u64::from(folder.index.files_total);
                let index_status = map_index_summary(folder.index);
                CorpusSourceDto {
                    id,
                    provider: PROVIDER_ID.to_string(),
                    name: folder.name,
                    display_path: folder.root.clone(),
                    root_path: exists.then_some(folder.root),
                    exists,
                    pinned: folder.pinned,
                    entry_count,
                    last_activity_at: Some(folder.last_opened_at),
                    index_status,
                    capabilities: explorer_capabilities(exists),
                }
            })
            .collect())
    }
}

#[async_trait]
impl CorpusBrowserPort for ExplorerCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn list_entries(&self, req: &CorpusListRequestDto) -> Result<CorpusEntryPageDto> {
        let row = self.resolve_folder(&req.source_id).await?;
        let parent_path = normalize_relative_path(&req.parent_path)?;
        let page_size = req
            .page_size
            .unwrap_or(DEFAULT_LIST_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let (_, index_dir, offset) = self.manager.resolve_index(Path::new(&row.root)).await;
        let full_prefix = join_relative(&offset, &parent_path);

        match req.mode {
            CorpusListMode::Directory => {
                let mapped_cursor = map_directory_cursor_in(&offset, req.cursor.as_deref());
                let Some(page) = registry::list_directory_page(
                    &index_dir,
                    &full_prefix,
                    mapped_cursor.as_deref(),
                    page_size,
                )
                .await?
                else {
                    return Ok(CorpusEntryPageDto {
                        source_id: req.source_id.clone(),
                        parent_path,
                        entries: Vec::new(),
                        next_cursor: None,
                        total_estimate: Some(0),
                    });
                };

                let mut entries = Vec::with_capacity(page.dirs.len() + page.files.len());
                for dir in page.dirs {
                    let path = join_relative(&parent_path, &dir.name);
                    entries.push(CorpusEntryDto {
                        source_id: req.source_id.clone(),
                        path,
                        name: dir.name,
                        kind: CorpusEntryKind::Directory,
                        size_bytes: None,
                        modified_at: None,
                        language: None,
                        extension: None,
                        child_count: Some(dir.entry_count),
                        embedded: None,
                    });
                }
                for file in page.files {
                    if let Some(entry) = entry_from_row(&req.source_id, &offset, file) {
                        entries.push(entry);
                    }
                }
                let next_cursor = map_directory_cursor_out(&offset, page.next_cursor);
                Ok(CorpusEntryPageDto {
                    source_id: req.source_id.clone(),
                    parent_path,
                    entries,
                    next_cursor,
                    total_estimate: None,
                })
            }
            CorpusListMode::Flat => {
                let mapped_cursor = req.cursor.as_deref().map(|cursor| {
                    if offset.is_empty() {
                        cursor.to_string()
                    } else {
                        join_relative(&offset, cursor)
                    }
                });
                let Some(page) = registry::list_documents_page(
                    &index_dir,
                    &full_prefix,
                    req.query.as_deref(),
                    req.extension.as_deref(),
                    mapped_cursor.as_deref(),
                    page_size,
                )
                .await?
                else {
                    return Ok(CorpusEntryPageDto {
                        source_id: req.source_id.clone(),
                        parent_path,
                        entries: Vec::new(),
                        next_cursor: None,
                        total_estimate: Some(0),
                    });
                };

                let entries = page
                    .items
                    .into_iter()
                    .filter_map(|item| entry_from_row(&req.source_id, &offset, item))
                    .collect();
                let next_cursor = page.next_cursor.and_then(|key| strip_offset(&offset, &key));
                let has_filters = req.query.as_deref().is_some_and(|q| !q.trim().is_empty())
                    || req
                        .extension
                        .as_deref()
                        .is_some_and(|e| !e.trim().is_empty());
                let total_estimate = if !has_filters && req.cursor.is_none() {
                    registry::inspect(&index_dir, &full_prefix)
                        .await
                        .ok()
                        .flatten()
                        .map(|inspected| u64::from(inspected.counts.documents_total))
                } else {
                    None
                };

                Ok(CorpusEntryPageDto {
                    source_id: req.source_id.clone(),
                    parent_path,
                    entries,
                    next_cursor,
                    total_estimate,
                })
            }
        }
    }

    async fn read_entry(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<CorpusEntryContentDto> {
        let row = self.resolve_folder(source_id).await?;
        let source_id = source_id.clone();
        let entry_path = entry_path.to_string();
        let root = row.root;

        tokio::task::spawn_blocking(move || {
            let scope = Scope::open_path(Path::new(&root))?;
            let scoped = scope.resolve_exact(&entry_path)?;
            let file_dto = fs::read_file(&scope, &scoped.relative)?;
            let modified_at = std::fs::metadata(&scoped.canonical)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .map(|time| DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Secs, true));
            let guessed_mime = FileFormat::mime_type_of(Path::new(&file_dto.path));
            let mime_type = if !file_dto.binary && guessed_mime == "application/octet-stream" {
                "text/plain".to_string()
            } else {
                guessed_mime.to_string()
            };
            let name = basename(&file_dto.path);
            let line_count = file_dto.text.as_ref().map(|_| file_dto.line_count);
            Ok(CorpusEntryContentDto {
                source_id,
                path: file_dto.path,
                name,
                mime_type,
                language: file_dto.language,
                size_bytes: file_dto.size_bytes,
                modified_at,
                text: file_dto.text,
                line_count,
                binary: file_dto.binary,
                too_large: file_dto.too_large,
                max_text_bytes: Some(fs::MAX_TEXT_BYTES),
                root_path: Some(root),
            })
        })
        .await
        .map_err(|error| AppError::InternalError(format!("Explorer corpus read failed: {error}")))?
    }

    async fn read_entry_bytes(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<Vec<u8>> {
        let row = self.resolve_folder(source_id).await?;
        let entry_path = entry_path.to_string();
        let root = row.root;
        let memory_probe = Arc::clone(&self.memory_probe);

        tokio::task::spawn_blocking(move || {
            let scope = Scope::open_path(Path::new(&root))?;
            let scoped = scope.resolve_exact(&entry_path)?;
            let read_error = |error: std::io::Error| AppError::FileRead {
                path: scoped.relative.clone(),
                reason: error.to_string(),
            };
            let mut handle = scoped.open_file().map_err(read_error)?;
            let metadata = handle.metadata().map_err(read_error)?;
            if !metadata.is_file() {
                return Err(AppError::InvalidInput(format!(
                    "Cannot read directory as file: {}",
                    scoped.relative
                )));
            }
            let size = metadata.len();
            check_read_bytes_admission(size, memory_probe.available_memory_bytes()).into_result(
                MemoryOperation::Preview,
                &scoped.canonical,
                size,
            )?;

            let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
            handle.read_to_end(&mut bytes).map_err(read_error)?;
            Ok(bytes)
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Explorer corpus binary read failed: {error}"))
        })?
    }
}

#[async_trait]
impl CorpusSearchPort for ExplorerCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto> {
        let row = self.resolve_folder(&req.source_id).await?;
        let root_path = PathBuf::from(&row.root);
        let index_state = self.folder_index_state(&root_path).await;
        let query = req.query.trim();
        if query.is_empty() {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits: Vec::new(),
                next_cursor: None,
                index_state,
                truncated: false,
            });
        }

        let page_size = req
            .page_size
            .unwrap_or(DEFAULT_SEARCH_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let phase = parse_search_cursor(req.cursor.as_deref())?;
        let path_prefix = normalize_relative_path(req.path_prefix.as_deref().unwrap_or(""))?;
        let (_, index_dir, index_offset) = self.manager.resolve_index(&root_path).await;
        let full_prefix = join_relative(&index_offset, &path_prefix);

        let offset = match phase {
            SearchCursor::Path(rel_cursor) => {
                let mapped_cursor = map_path_cursor_in(&index_offset, rel_cursor);
                let Some(path_page) = registry::list_path_matches_excluding_fts(
                    &index_dir,
                    &full_prefix,
                    query,
                    mapped_cursor.as_deref(),
                    page_size,
                )
                .await?
                else {
                    return Ok(CorpusSearchPageDto {
                        source_id: req.source_id.clone(),
                        hits: Vec::new(),
                        next_cursor: None,
                        index_state,
                        truncated: false,
                    });
                };

                let hits = path_page
                    .items
                    .into_iter()
                    .filter_map(|item| strip_offset(&index_offset, &item.key))
                    .map(|path| path_hit(&req.source_id, path))
                    .collect();
                let next_cursor = map_path_cursor_out(&index_offset, path_page.next_cursor);
                return Ok(CorpusSearchPageDto {
                    source_id: req.source_id.clone(),
                    hits,
                    next_cursor,
                    index_state,
                    truncated: false,
                });
            }
            SearchCursor::Content(offset) => offset,
        };

        let (mut hits, has_more_content, truncated, raw_consumed, hybrid_seen_paths) =
            if let Some(folder_search) = self.manager.search_for(&root_path).await {
                let offset_usize = offset as usize;
                let max_top_k = self.max_search_top_k;
                if offset_usize >= max_top_k {
                    (
                        Vec::new(),
                        false,
                        true,
                        0usize,
                        std::collections::HashSet::new(),
                    )
                } else {
                    let end = offset_usize
                        .saturating_add(page_size as usize)
                        .min(max_top_k);
                    let top_k = end.saturating_add(1);
                    let raw_hits = folder_search
                        .search(
                            query,
                            (!path_prefix.is_empty()).then_some(path_prefix.as_str()),
                            top_k,
                        )
                        .await?;
                    let mut mapped: Vec<CorpusSearchHitDto> = raw_hits
                        .into_iter()
                        .map(|hit| {
                            let name = basename(&hit.path);
                            let language = language_for(&hit.path);
                            CorpusSearchHitDto {
                                source_id: req.source_id.clone(),
                                path: hit.path,
                                name,
                                language,
                                start_line: Some(hit.start_line),
                                end_line: Some(hit.end_line),
                                snippet: hit.text,
                                score: hit.score,
                                match_kind: CorpusSearchMatchKind::Hybrid,
                            }
                        })
                        .collect();
                    let more_beyond_end = mapped.len() > end;
                    let truncated = end >= max_top_k && more_beyond_end;
                    let has_more = end < max_top_k && more_beyond_end;
                    mapped.sort_by(cmp_search_hits);
                    let seen_paths: std::collections::HashSet<String> = if !has_more && !truncated {
                        mapped.iter().map(|hit| hit.path.clone()).collect()
                    } else {
                        std::collections::HashSet::new()
                    };
                    let take_count = end.saturating_sub(offset_usize);
                    let page_hits: Vec<CorpusSearchHitDto> = mapped
                        .into_iter()
                        .skip(offset_usize)
                        .take(take_count)
                        .collect();
                    let consumed = page_hits.len();
                    (page_hits, has_more, truncated, consumed, seen_paths)
                }
            } else if let Some(fts_page) =
                registry::search_passages_fts(&index_dir, &full_prefix, query, offset, page_size)
                    .await?
            {
                let raw_fts_len = fts_page.hits.len();
                let mut page_hits: Vec<CorpusSearchHitDto> = fts_page
                    .hits
                    .into_iter()
                    .filter_map(|hit| {
                        let path = strip_offset(&index_offset, &hit.passage.document)?;
                        let name = basename(&path);
                        let language = language_for(&path);
                        let start_line = u32::try_from(hit.passage.start).unwrap_or(u32::MAX);
                        let end_line = u32::try_from(hit.passage.end).unwrap_or(u32::MAX);
                        Some(CorpusSearchHitDto {
                            source_id: req.source_id.clone(),
                            path,
                            name,
                            language,
                            start_line: Some(start_line),
                            end_line: Some(end_line),
                            snippet: chunker::body_of(&hit.passage.text).to_string(),
                            score: stable_bm25_score(hit.bm25),
                            match_kind: CorpusSearchMatchKind::Lexical,
                        })
                    })
                    .collect();
                page_hits.sort_by(cmp_search_hits);
                (
                    page_hits,
                    fts_page.has_more,
                    false,
                    raw_fts_len,
                    std::collections::HashSet::new(),
                )
            } else {
                (
                    Vec::new(),
                    false,
                    false,
                    0usize,
                    std::collections::HashSet::new(),
                )
            };

        if has_more_content {
            let next_offset =
                offset.saturating_add(u32::try_from(raw_consumed).unwrap_or(page_size));
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits,
                next_cursor: Some(format!("c:{next_offset}")),
                index_state,
                truncated: false,
            });
        }

        // When hybrid content search hits `max_search_top_k`, stop explicitly
        // with `truncated: true` rather than jumping over unreturned content
        // matches into filename-only hits.
        if truncated {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits,
                next_cursor: None,
                index_state,
                truncated: true,
            });
        }

        // Content hits are exhausted without truncation: transition cleanly to
        // keyset-paginated filename/path matches excluding documents that
        // already matched in FTS so no file is ever duplicated within or across
        // pages.
        let remaining = (page_size as usize).saturating_sub(hits.len());
        let next_cursor = if remaining == 0 {
            let has_path_hits =
                registry::list_path_matches_excluding_fts(&index_dir, &full_prefix, query, None, 1)
                    .await?
                    .is_some_and(|page| !page.items.is_empty());
            has_path_hits.then(|| "p:".to_string())
        } else if let Some(path_page) = registry::list_path_matches_excluding_fts(
            &index_dir,
            &full_prefix,
            query,
            None,
            u32::try_from(remaining).unwrap_or(page_size),
        )
        .await?
        {
            for item in path_page.items {
                if let Some(path) = strip_offset(&index_offset, &item.key) {
                    if !hybrid_seen_paths.contains(&path) {
                        hits.push(path_hit(&req.source_id, path));
                    }
                }
            }
            map_path_cursor_out(&index_offset, path_page.next_cursor)
        } else {
            None
        };

        Ok(CorpusSearchPageDto {
            source_id: req.source_id.clone(),
            hits,
            next_cursor,
            index_state,
            truncated: false,
        })
    }
}

#[async_trait]
impl CorpusActionPort for ExplorerCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn reveal_entry(&self, source_id: &CorpusSourceId, entry_path: &str) -> Result<()> {
        let row = self.resolve_folder(source_id).await?;
        let root = row.root;
        let entry_path = entry_path.to_string();
        let canonical = tokio::task::spawn_blocking(move || {
            let scope = Scope::open_path(Path::new(&root))?;
            let scoped = scope.resolve_exact(&entry_path)?;
            Ok::<PathBuf, AppError>(scoped.canonical)
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Explorer corpus reveal failed: {error}"))
        })??;

        self.file_system.show_in_folder(&canonical).await
    }
}
