//! Library provider adapter for the unified `CorpusSource` ports.
//!
//! Exposes user local watched folders from `FileLibraryPort::indexed_folders()`
//! behind `lattice-core`'s segregated corpus traits:
//! - Resolves source IDs strictly against `FileLibraryPort::indexed_folders()`.
//! - Enforces `FileAccessConfig::validate_path` (`AllowedRoots`) and folder
//!   containment for every read, byte transfer, and reveal.
//! - Excludes internal `.lattice/files` and web-archive directories from
//!   `open_in_explorer` and `root_path`.
//! - Delegates text reads, byte reads, reveals, and scoped hybrid search to
//!   the existing Library use cases and core ports.

use super::dto::{ReadFileBytesRequestDto, ReadFileContentRequestDto, ShowInFolderRequestDto};
use super::use_cases::{ReadFileBytesUseCase, ReadFileContentUseCase, ShowInFolderUseCase};
use crate::infrastructure::security::FileAccessConfig;
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryDto, CorpusEntryPageDto, CorpusIndexSummaryDto,
    CorpusListRequestDto, CorpusSearchHitDto, CorpusSearchPageDto, CorpusSearchRequestDto,
    CorpusSourceDto,
};
use lattice_core::application::contracts::file_library::IndexedFolder;
use lattice_core::application::contracts::search::SearchRequestDto;
use lattice_core::application::ports::corpus::{
    CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort, CorpusSearchPort,
};
use lattice_core::application::ports::file_library::FileLibraryPort;
use lattice_core::application::ports::hybrid_search::HybridSearchTrait;
use lattice_core::application::ports::DocumentRepository;
use lattice_core::domain::corpus::{
    CorpusCapabilities, CorpusEntryKind, CorpusIndexState, CorpusListMode, CorpusSearchMatchKind,
    CorpusSourceId,
};
use lattice_core::domain::entities::Document;
use lattice_core::domain::ports::article_archive::ArticleArchive;
use lattice_core::domain::value_objects::file_type::FileFormat;
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::fs::roots;
use lattice_core::shared::path_safety::reject_parent_components;
use lattice_core::shared::{AppError, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Provider identifier for Library watched-folder corpus sources.
pub const PROVIDER_ID: &str = "library";

/// Default batch size for keyset-paginated entry listings (never a total cap).
const DEFAULT_LIST_PAGE_SIZE: u32 = 200;

/// Default batch size for search result pages (never a total cap).
const DEFAULT_SEARCH_PAGE_SIZE: u32 = 50;

/// Upper bound on a single IPC page request to guard against OOM/DoS from
/// unbounded `page_size` values (e.g. `u32::MAX`). Callers still traverse
/// arbitrarily large corpora by following `next_cursor`.
const MAX_PAGE_SIZE: u32 = 1_000;

/// Upper bound on the in-memory ranked `top_k` candidate buffer requested from
/// hybrid search so crafted search cursors cannot exhaust process memory.
const MAX_SEARCH_TOP_K: usize = 10_000;

/// Corpus source adapter backed by Library watched folders and indexed documents.
pub struct LibraryCorpusAdapter {
    file_library: Arc<dyn FileLibraryPort>,
    document_repo: Arc<dyn DocumentRepository>,
    web_archive: Arc<dyn ArticleArchive>,
    read_content: Arc<ReadFileContentUseCase>,
    read_bytes: Arc<ReadFileBytesUseCase>,
    show_in_folder: Arc<ShowInFolderUseCase>,
    file_access_config: Arc<FileAccessConfig>,
    hybrid_search: Arc<dyn HybridSearchTrait>,
}

impl LibraryCorpusAdapter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        file_library: Arc<dyn FileLibraryPort>,
        document_repo: Arc<dyn DocumentRepository>,
        web_archive: Arc<dyn ArticleArchive>,
        read_content: Arc<ReadFileContentUseCase>,
        read_bytes: Arc<ReadFileBytesUseCase>,
        show_in_folder: Arc<ShowInFolderUseCase>,
        file_access_config: Arc<FileAccessConfig>,
        hybrid_search: Arc<dyn HybridSearchTrait>,
    ) -> Self {
        Self {
            file_library,
            document_repo,
            web_archive,
            read_content,
            read_bytes,
            show_in_folder,
            file_access_config,
            hybrid_search,
        }
    }

    async fn resolve_folder(&self, source_id: &CorpusSourceId) -> Result<(IndexedFolder, PathBuf)> {
        if source_id.provider() != PROVIDER_ID {
            return Err(AppError::NotFound(format!(
                "Library corpus source not found: {source_id}"
            )));
        }
        let folders = self.file_library.indexed_folders().await?;
        let target_id = source_id.clone();
        let matched = tokio::task::spawn_blocking(move || {
            for folder in folders {
                let canonical = canonicalize_or_self(Path::new(&folder.path));
                let canonical_str = canonical.to_string_lossy();
                if CorpusSourceId::from_canonical_root(PROVIDER_ID, &canonical_str) == target_id {
                    return Some((folder, canonical));
                }
            }
            None
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Failed to resolve library corpus folder: {error}"))
        })?;
        matched.ok_or_else(|| {
            AppError::NotFound(format!("Library corpus source not found: {source_id}"))
        })
    }

    fn resolve_contained_file(
        &self,
        folder: &IndexedFolder,
        canonical_root: &Path,
        entry_path: &str,
    ) -> Result<(String, PathBuf)> {
        let relative = normalize_relative_path(entry_path)?;
        if relative.is_empty() {
            return Err(AppError::InvalidInput(
                "Entry path cannot be empty".to_string(),
            ));
        }
        let mut candidate = canonical_root.to_path_buf();
        for segment in relative.split('/') {
            candidate.push(segment);
        }
        let validated = self
            .file_access_config
            .validate_path(&candidate)
            .map_err(|error| AppError::PermissionDenied(format!("Invalid file path: {error}")))?;
        let raw_root = Path::new(&folder.path);
        if !validated.starts_with(canonical_root) && !validated.starts_with(raw_root) {
            return Err(AppError::PermissionDenied(format!(
                "Entry path escapes corpus root: {entry_path}"
            )));
        }
        Ok((relative, validated))
    }

    async fn folder_documents(
        &self,
        folder: &IndexedFolder,
        canonical_root: &Path,
    ) -> Result<Vec<(String, Document)>> {
        let raw_root = PathBuf::from(&folder.path);
        let canonical_root = canonical_root.to_path_buf();
        let docs = self.document_repo.list_metadata().await?;
        tokio::task::spawn_blocking(move || {
            let mut scoped: Vec<(String, Document)> = docs
                .into_iter()
                .filter_map(|doc| {
                    let rel = relative_under_roots(doc.file_path(), &raw_root, &canonical_root)?;
                    Some((rel, doc))
                })
                .collect();
            scoped.sort_by(|(a, _), (b, _)| a.cmp(b));
            scoped
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Failed to scope library documents: {error}"))
        })
    }
}

fn is_internal_app_folder(web_archive: &dyn ArticleArchive, raw: &Path, canonical: &Path) -> bool {
    if web_archive.owns(raw) || web_archive.owns(canonical) {
        return true;
    }
    let internal_roots = [
        roots::library_root().ok(),
        roots::web_archive_root().ok(),
        roots::web_snapshots_root().ok(),
    ];
    for root in internal_roots.into_iter().flatten() {
        let root_canonical = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if raw.starts_with(&root)
            || canonical.starts_with(&root_canonical)
            || canonical.starts_with(&root)
        {
            return true;
        }
    }
    has_internal_lattice_segment(raw) || has_internal_lattice_segment(canonical)
}

fn canonicalize_or_self(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn has_internal_lattice_segment(path: &Path) -> bool {
    let mut prev_lattice = false;
    for component in path.components() {
        if let Component::Normal(segment) = component {
            let name = segment.to_string_lossy();
            if prev_lattice && matches!(name.as_ref(), "files" | "web-archive" | "web-snapshots") {
                return true;
            }
            prev_lattice = name == ".lattice";
        } else {
            prev_lattice = false;
        }
    }
    false
}

fn folder_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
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

fn relative_under_roots(doc_path: &Path, raw_root: &Path, canonical_root: &Path) -> Option<String> {
    let rel_buf = if let Ok(rel) = doc_path.strip_prefix(canonical_root) {
        rel.to_path_buf()
    } else if let Ok(rel) = doc_path.strip_prefix(raw_root) {
        rel.to_path_buf()
    } else {
        std::fs::canonicalize(doc_path)
            .ok()?
            .strip_prefix(canonical_root)
            .ok()?
            .to_path_buf()
    };

    let parts: Vec<String> = rel_buf
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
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

fn join_relative(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

fn under_parent(path: &str, parent: &str) -> bool {
    if parent.is_empty() {
        return true;
    }
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn rest_after_parent<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    if parent.is_empty() {
        return Some(path);
    }
    path.strip_prefix(parent)?.strip_prefix('/')
}

fn entry_from_document(
    source_id: &CorpusSourceId,
    rel_path: String,
    doc: &Document,
) -> CorpusEntryDto {
    let name = basename(&rel_path);
    let language = language_for(&rel_path);
    let extension = extension_of(&rel_path);
    CorpusEntryDto {
        source_id: source_id.clone(),
        path: rel_path,
        name,
        kind: CorpusEntryKind::File,
        size_bytes: u64::try_from(doc.size_bytes()).ok(),
        modified_at: Some(doc.modified_at().to_rfc3339_opts(SecondsFormat::Secs, true)),
        language,
        extension,
        child_count: None,
        embedded: Some(doc.is_indexed()),
    }
}

fn folder_index_state(folder: &IndexedFolder) -> CorpusIndexState {
    if folder.document_count > 0 || folder.last_scan.is_some() {
        CorpusIndexState::Indexed
    } else {
        CorpusIndexState::NotIndexed
    }
}

#[async_trait]
impl CorpusCatalogPort for LibraryCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn list_sources(&self) -> Result<Vec<CorpusSourceDto>> {
        let folders = self.file_library.indexed_folders().await?;
        let web_archive = Arc::clone(&self.web_archive);
        tokio::task::spawn_blocking(move || {
            let mut sources = Vec::with_capacity(folders.len());
            for folder in folders {
                let raw_path = Path::new(&folder.path);
                let canonical = canonicalize_or_self(raw_path);
                let canonical_str = canonical.to_string_lossy().into_owned();
                let exists = canonical.is_dir();
                let is_user_local_folder =
                    !is_internal_app_folder(web_archive.as_ref(), raw_path, &canonical);
                let capabilities = CorpusCapabilities::library_folder(is_user_local_folder, exists);
                let id = CorpusSourceId::from_canonical_root(PROVIDER_ID, &canonical_str);
                let entry_count = u64::try_from(folder.document_count).unwrap_or(0);
                let files_total = u32::try_from(folder.document_count).unwrap_or(u32::MAX);
                let state = folder_index_state(&folder);

                sources.push(CorpusSourceDto {
                    id,
                    provider: PROVIDER_ID.to_string(),
                    name: folder_display_name(raw_path),
                    display_path: folder.path.clone(),
                    root_path: (is_user_local_folder && exists).then_some(canonical_str),
                    exists,
                    pinned: false,
                    entry_count,
                    last_activity_at: folder.last_scan.or(Some(folder.created_at)),
                    index_status: CorpusIndexSummaryDto {
                        state,
                        files_total,
                        files_indexed: files_total,
                        passages_total: 0,
                        passages_embedded: 0,
                        eta_seconds: None,
                        message: None,
                    },
                    capabilities,
                });
            }
            sources
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Failed to list library corpus sources: {error}"))
        })
    }
}

#[async_trait]
impl CorpusBrowserPort for LibraryCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn list_entries(&self, req: &CorpusListRequestDto) -> Result<CorpusEntryPageDto> {
        let (folder, canonical_root) = self.resolve_folder(&req.source_id).await?;
        let parent_path = normalize_relative_path(&req.parent_path)?;
        let page_size = req
            .page_size
            .unwrap_or(DEFAULT_LIST_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE) as usize;
        let scoped_docs = self.folder_documents(&folder, &canonical_root).await?;

        match req.mode {
            CorpusListMode::Directory => {
                let mut dir_counts: BTreeMap<String, u64> = BTreeMap::new();
                let mut immediate_files: Vec<(String, Document)> = Vec::new();
                for (rel_path, doc) in scoped_docs {
                    let Some(rest) = rest_after_parent(&rel_path, &parent_path) else {
                        continue;
                    };
                    if let Some((dir_name, _)) = rest.split_once('/') {
                        *dir_counts.entry(dir_name.to_string()).or_insert(0) += 1;
                    } else {
                        immediate_files.push((rel_path, doc));
                    }
                }

                let (dir_cursor, file_cursor, in_files_phase) = match req.cursor.as_deref() {
                    None => (None, None, false),
                    Some(raw) => {
                        if let Some(name) = raw.strip_prefix("d:") {
                            (Some(name), None, false)
                        } else if let Some(key) = raw.strip_prefix("f:") {
                            (None, Some(key), true)
                        } else {
                            return Err(AppError::InvalidInput(format!(
                                "Invalid directory cursor: {raw}"
                            )));
                        }
                    }
                };

                let capacity =
                    page_size.min(dir_counts.len().saturating_add(immediate_files.len()));
                let mut entries = Vec::with_capacity(capacity);
                if !in_files_phase {
                    let mut matching_dirs: Vec<(String, u64)> = dir_counts
                        .into_iter()
                        .filter(|(name, _)| dir_cursor.is_none_or(|c| name.as_str() > c))
                        .collect();
                    let has_more_dirs = matching_dirs.len() > page_size;
                    matching_dirs.truncate(page_size);
                    for (name, count) in matching_dirs {
                        let path = join_relative(&parent_path, &name);
                        entries.push(CorpusEntryDto {
                            source_id: req.source_id.clone(),
                            path,
                            name,
                            kind: CorpusEntryKind::Directory,
                            size_bytes: None,
                            modified_at: None,
                            language: None,
                            extension: None,
                            child_count: Some(count),
                            embedded: None,
                        });
                    }
                    if has_more_dirs {
                        let next_cursor = entries.last().map(|dir| format!("d:{}", dir.name));
                        return Ok(CorpusEntryPageDto {
                            source_id: req.source_id.clone(),
                            parent_path,
                            entries,
                            next_cursor,
                            total_estimate: None,
                        });
                    }
                    if entries.len() == page_size {
                        let next_cursor = (!immediate_files.is_empty()).then(|| "f:".to_string());
                        return Ok(CorpusEntryPageDto {
                            source_id: req.source_id.clone(),
                            parent_path,
                            entries,
                            next_cursor,
                            total_estimate: None,
                        });
                    }
                }

                let remaining = page_size.saturating_sub(entries.len());
                let mut matching_files: Vec<(String, Document)> = immediate_files
                    .into_iter()
                    .filter(|(path, _)| file_cursor.is_none_or(|c| path.as_str() > c))
                    .collect();
                let has_more_files = matching_files.len() > remaining;
                matching_files.truncate(remaining);
                for (path, doc) in matching_files {
                    entries.push(entry_from_document(&req.source_id, path, &doc));
                }
                let next_cursor = has_more_files
                    .then(|| entries.last().map(|entry| format!("f:{}", entry.path)))
                    .flatten();

                Ok(CorpusEntryPageDto {
                    source_id: req.source_id.clone(),
                    parent_path,
                    entries,
                    next_cursor,
                    total_estimate: None,
                })
            }
            CorpusListMode::Flat => {
                let query_lower = req
                    .query
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase);
                let ext_lower = req
                    .extension
                    .as_deref()
                    .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                    .filter(|e| !e.is_empty());

                let filtered: Vec<(String, Document)> = scoped_docs
                    .into_iter()
                    .filter(|(path, _)| under_parent(path, &parent_path))
                    .filter(|(path, doc)| match &query_lower {
                        Some(q) => {
                            path.to_lowercase().contains(q)
                                || doc.file_name().to_lowercase().contains(q)
                        }
                        None => true,
                    })
                    .filter(|(path, _)| match &ext_lower {
                        Some(ext) => extension_of(path).as_deref() == Some(ext.as_str()),
                        None => true,
                    })
                    .collect();

                let total_estimate = Some(filtered.len() as u64);
                let mut paged: Vec<(String, Document)> = filtered
                    .into_iter()
                    .filter(|(path, _)| req.cursor.as_deref().is_none_or(|c| path.as_str() > c))
                    .take(page_size.saturating_add(1))
                    .collect();

                let has_more = paged.len() > page_size;
                paged.truncate(page_size);
                let entries: Vec<CorpusEntryDto> = paged
                    .into_iter()
                    .map(|(path, doc)| entry_from_document(&req.source_id, path, &doc))
                    .collect();
                let next_cursor = has_more
                    .then(|| entries.last().map(|entry| entry.path.clone()))
                    .flatten();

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
        let (folder, canonical_root) = self.resolve_folder(source_id).await?;
        let (relative, validated) =
            self.resolve_contained_file(&folder, &canonical_root, entry_path)?;
        let validated_str = validated.to_string_lossy().into_owned();

        let metadata = tokio::fs::metadata(&validated).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                AppError::NotFound(format!("File not found: {relative}"))
            } else {
                AppError::FileRead {
                    path: relative.clone(),
                    reason: error.to_string(),
                }
            }
        })?;
        if !metadata.is_file() {
            return Err(AppError::InvalidInput(format!(
                "Cannot read directory as file: {relative}"
            )));
        }

        let size_bytes = metadata.len();
        let modified_at = metadata
            .modified()
            .ok()
            .map(|time| DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Secs, true));
        let language = language_for(&relative);
        let mime_type = FileFormat::mime_type_of(&validated).to_string();
        let name = basename(&relative);
        let raw_folder_path = PathBuf::from(&folder.path);
        let canonical_for_check = canonical_root.clone();
        let web_archive = Arc::clone(&self.web_archive);
        let is_user_local_folder = tokio::task::spawn_blocking(move || {
            !is_internal_app_folder(web_archive.as_ref(), &raw_folder_path, &canonical_for_check)
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Failed to classify library corpus folder: {error}"))
        })?;
        let root_path = is_user_local_folder.then(|| canonical_root.to_string_lossy().into_owned());

        match self
            .read_content
            .execute(ReadFileContentRequestDto {
                path: validated_str,
            })
            .await
        {
            Ok(content) => {
                let line_count = u32::try_from(content.content.lines().count()).unwrap_or(u32::MAX);
                Ok(CorpusEntryContentDto {
                    source_id: source_id.clone(),
                    path: relative,
                    name,
                    mime_type,
                    language,
                    size_bytes,
                    modified_at,
                    text: Some(content.content),
                    line_count: Some(line_count),
                    binary: false,
                    too_large: false,
                    root_path,
                })
            }
            Err(AppError::FileRead { ref reason, .. })
                if reason.contains("UTF-8") || reason.contains("utf-8") =>
            {
                Ok(CorpusEntryContentDto {
                    source_id: source_id.clone(),
                    path: relative,
                    name,
                    mime_type,
                    language,
                    size_bytes,
                    modified_at,
                    text: None,
                    line_count: None,
                    binary: true,
                    too_large: false,
                    root_path,
                })
            }
            Err(AppError::InsufficientMemory(_)) => Ok(CorpusEntryContentDto {
                source_id: source_id.clone(),
                path: relative,
                name,
                mime_type,
                language,
                size_bytes,
                modified_at,
                text: None,
                line_count: None,
                binary: false,
                too_large: true,
                root_path,
            }),
            Err(error) => Err(error),
        }
    }

    async fn read_entry_bytes(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<Vec<u8>> {
        let (folder, canonical_root) = self.resolve_folder(source_id).await?;
        let (_, validated) = self.resolve_contained_file(&folder, &canonical_root, entry_path)?;
        self.read_bytes
            .execute(ReadFileBytesRequestDto {
                path: validated.to_string_lossy().into_owned(),
            })
            .await
    }
}

#[async_trait]
impl CorpusSearchPort for LibraryCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto> {
        let (folder, canonical_root) = self.resolve_folder(&req.source_id).await?;
        let index_state = folder_index_state(&folder);
        let query = req.query.trim();
        if query.is_empty() {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits: Vec::new(),
                next_cursor: None,
                index_state,
            });
        }

        let page_size = req
            .page_size
            .unwrap_or(DEFAULT_SEARCH_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let offset: u32 = match req.cursor.as_deref() {
            None => 0,
            Some(raw) => raw
                .parse::<u32>()
                .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?,
        };
        let offset_usize = offset as usize;
        if offset_usize >= MAX_SEARCH_TOP_K {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits: Vec::new(),
                next_cursor: None,
                index_state,
            });
        }
        let path_prefix = normalize_relative_path(req.path_prefix.as_deref().unwrap_or(""))?;
        let scoped_docs: Vec<(String, Document)> = self
            .folder_documents(&folder, &canonical_root)
            .await?
            .into_iter()
            .filter(|(rel_path, _)| under_parent(rel_path, &path_prefix))
            .collect();
        if scoped_docs.is_empty() {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits: Vec::new(),
                next_cursor: None,
                index_state,
            });
        }

        let by_id: HashMap<String, String> = scoped_docs
            .iter()
            .map(|(rel_path, doc)| (doc.id().as_str().to_string(), rel_path.clone()))
            .collect();
        let allowed_ids: HashSet<String> = by_id.keys().cloned().collect();

        let end = offset_usize
            .saturating_add(page_size as usize)
            .min(MAX_SEARCH_TOP_K);
        let top_k = end
            .saturating_add(1)
            .min(MAX_SEARCH_TOP_K.saturating_add(1));
        let response = self
            .hybrid_search
            .execute_scoped(
                SearchRequestDto::hybrid(query, top_k),
                None,
                Some(&allowed_ids),
            )
            .await?;

        let raw_hits: Vec<CorpusSearchHitDto> = response
            .results
            .into_iter()
            .filter_map(|result| {
                let doc_id = result.document_id.as_deref().unwrap_or(&result.id);
                let path = by_id.get(doc_id)?.clone();
                let name = basename(&path);
                let language = language_for(&path);
                let match_kind = if result.vector_score.is_some() {
                    CorpusSearchMatchKind::Hybrid
                } else {
                    CorpusSearchMatchKind::Lexical
                };
                Some(CorpusSearchHitDto {
                    source_id: req.source_id.clone(),
                    path,
                    name,
                    language,
                    start_line: None,
                    end_line: None,
                    snippet: result.content,
                    score: result.score,
                    match_kind,
                })
            })
            .collect();

        let has_more = end < MAX_SEARCH_TOP_K && raw_hits.len() > end;
        let mut hits: Vec<CorpusSearchHitDto> = raw_hits
            .into_iter()
            .skip(offset_usize)
            .take(page_size as usize)
            .collect();

        if offset == 0 {
            let query_lower = query.to_lowercase();
            let seen: HashSet<String> = hits.iter().map(|hit| hit.path.clone()).collect();
            let mut path_hits_added = 0usize;
            for (path, _) in &scoped_docs {
                if path_hits_added >= page_size as usize {
                    break;
                }
                if seen.contains(path) || !path.to_lowercase().contains(&query_lower) {
                    continue;
                }
                let name = basename(path);
                let language = language_for(path);
                hits.push(CorpusSearchHitDto {
                    source_id: req.source_id.clone(),
                    path: path.clone(),
                    name,
                    language,
                    start_line: None,
                    end_line: None,
                    snippet: path.clone(),
                    score: 0.5,
                    match_kind: CorpusSearchMatchKind::Path,
                });
                path_hits_added += 1;
            }
        }

        let next_cursor = has_more.then(|| offset.saturating_add(page_size).to_string());
        Ok(CorpusSearchPageDto {
            source_id: req.source_id.clone(),
            hits,
            next_cursor,
            index_state,
        })
    }
}

#[async_trait]
impl CorpusActionPort for LibraryCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn reveal_entry(&self, source_id: &CorpusSourceId, entry_path: &str) -> Result<()> {
        let (folder, canonical_root) = self.resolve_folder(source_id).await?;
        let (_, validated) = self.resolve_contained_file(&folder, &canonical_root, entry_path)?;
        self.show_in_folder
            .execute(ShowInFolderRequestDto {
                path: validated.to_string_lossy().into_owned(),
            })
            .await?;
        Ok(())
    }
}
