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

mod search;
mod search_support;

use self::search_support::HybridSearchSnapshotCache;
use super::folders;
use super::fs;
use super::index::dto::{FolderIndexSummaryDto, FolderIndexSummaryState};
use super::index::manager::FolderIndexManager;
use super::index::search::join_relative;
use super::repository::{self, FolderRow};
use crate::infrastructure::passage_index::registry::{self, IndexedDocumentRow};
use crate::infrastructure::services::memory_admission::{
    check_read_bytes_admission, MemoryOperation, MemoryProbe, SysinfoMemoryProbe,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryDto, CorpusEntryPageDto, CorpusIndexSummaryDto,
    CorpusListRequestDto, CorpusSourceDto,
};
use lattice_core::application::ports::corpus::{
    CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort,
};
use lattice_core::application::ports::FileSystemPort;
use lattice_core::domain::corpus::{
    CorpusCapabilities, CorpusEntryKind, CorpusIndexState, CorpusListMode, CorpusSourceId,
};
use lattice_core::domain::value_objects::file_type::FileFormat;
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::path_safety::reject_parent_components;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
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

/// Bounded in-memory hybrid vector+BM25 candidate window per search session
/// (RAM/latency budget for the hybrid snapshot cache). Beyond this window,
/// search pagination continues via deduplicated read-only FTS5
/// (`hf:<snapshot_id>:<fts_offset>`) rather than truncating lexical results.
const DEFAULT_MAX_SEARCH_TOP_K: usize = 10_000;

/// Corpus source adapter backed by Explorer's `explorer_folders` table and
/// per-folder `passage_index` directories.
pub struct ExplorerCorpusAdapter {
    db: Database,
    manager: Arc<FolderIndexManager>,
    file_system: Arc<dyn FileSystemPort>,
    memory_probe: Arc<dyn MemoryProbe>,
    max_search_top_k: usize,
    hybrid_snapshots: Mutex<HybridSearchSnapshotCache>,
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
            max_search_top_k: DEFAULT_MAX_SEARCH_TOP_K,
            hybrid_snapshots: Mutex::new(HybridSearchSnapshotCache::default()),
        }
    }

    /// Override the OS memory probe (for deterministic admission testing).
    #[must_use]
    pub fn with_memory_probe(mut self, memory_probe: Arc<dyn MemoryProbe>) -> Self {
        self.memory_probe = memory_probe;
        self
    }

    /// Override the ranked-search candidate buffer guard (for deterministic
    /// truncation testing without indexing `DEFAULT_MAX_SEARCH_TOP_K` passages).
    #[cfg(test)]
    #[must_use]
    pub fn with_max_search_top_k(mut self, max_search_top_k: usize) -> Self {
        self.max_search_top_k = max_search_top_k;
        self
    }

    /// Override the hybrid snapshot cache byte budget (for deterministic LRU
    /// eviction testing without allocating `MAX_CACHE_BYTES`).
    #[cfg(test)]
    #[must_use]
    pub fn with_max_cache_bytes(mut self, max_cache_bytes: usize) -> Self {
        self.hybrid_snapshots =
            Mutex::new(HybridSearchSnapshotCache::with_max_bytes(max_cache_bytes));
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

fn strip_offset_ref<'a>(offset: &str, key: &'a str) -> Option<&'a str> {
    if offset.is_empty() {
        return Some(key);
    }
    key.strip_prefix(offset)?.strip_prefix('/')
}

fn strip_offset(offset: &str, key: &str) -> Option<String> {
    strip_offset_ref(offset, key).map(str::to_string)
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
