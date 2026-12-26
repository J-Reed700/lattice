use super::service::CompositeCorpusService;
use crate::features::explorer::corpus_adapter::ExplorerCorpusAdapter;
use crate::features::explorer::index::manager::{FolderIndexManager, ManagerConfig};
use crate::features::explorer::index::run::Limits;
use crate::features::explorer::index::store as explorer_store;
use crate::features::explorer::repository as explorer_repo;
use crate::features::search::trait_def::HybridSearchUseCaseFactory;
use crate::infrastructure::passage_index::chunking::NewPassage;
use crate::infrastructure::passage_index::testing::FakeEmbedder;
use crate::infrastructure::passage_index::{EmbedderSource, PassageStore};
use crate::infrastructure::services::memory_admission::FixedMemoryProbe;
use async_trait::async_trait;
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryDto, CorpusEntryPageDto, CorpusIndexSummaryDto,
    CorpusListRequestDto, CorpusSearchHitDto, CorpusSearchPageDto, CorpusSearchRequestDto,
    CorpusSourceDto,
};
use lattice_core::application::ports::corpus::{
    CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort, CorpusSearchPort,
};
use lattice_core::application::ports::{EmbeddingPort, FileSystemPort};
use lattice_core::domain::corpus::{
    CorpusCapabilities, CorpusEntryKind, CorpusIndexState, CorpusListMode, CorpusSearchMatchKind,
    CorpusSourceId,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

struct StubProvider {
    provider: &'static str,
    sources: Vec<CorpusSourceDto>,
    entries: Vec<String>,
    revealed: Mutex<Vec<(String, String)>>,
}

impl StubProvider {
    fn new(provider: &'static str, sources: Vec<CorpusSourceDto>, entries: Vec<String>) -> Self {
        Self {
            provider,
            sources,
            entries,
            revealed: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl CorpusCatalogPort for StubProvider {
    fn provider_id(&self) -> &'static str {
        self.provider
    }

    async fn list_sources(&self) -> Result<Vec<CorpusSourceDto>> {
        Ok(self.sources.clone())
    }
}

#[async_trait]
impl CorpusBrowserPort for StubProvider {
    fn provider_id(&self) -> &'static str {
        self.provider
    }

    async fn list_entries(&self, req: &CorpusListRequestDto) -> Result<CorpusEntryPageDto> {
        let page_size = req.page_size.unwrap_or(2).max(1) as usize;
        let mut filtered: Vec<String> = self
            .entries
            .iter()
            .filter(|path| req.cursor.as_deref().is_none_or(|c| path.as_str() > c))
            .cloned()
            .collect();
        filtered.sort();
        let has_more = filtered.len() > page_size;
        filtered.truncate(page_size);
        let next_cursor = has_more.then(|| filtered.last().cloned()).flatten();
        let entries = filtered
            .into_iter()
            .map(|path| CorpusEntryDto {
                source_id: req.source_id.clone(),
                name: path.rsplit('/').next().unwrap_or(&path).to_string(),
                path,
                kind: CorpusEntryKind::File,
                size_bytes: Some(12),
                modified_at: None,
                language: None,
                extension: None,
                child_count: None,
                embedded: Some(true),
            })
            .collect();
        Ok(CorpusEntryPageDto {
            source_id: req.source_id.clone(),
            parent_path: req.parent_path.clone(),
            entries,
            next_cursor,
            total_estimate: Some(self.entries.len() as u64),
        })
    }

    async fn read_entry(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<CorpusEntryContentDto> {
        Ok(CorpusEntryContentDto {
            source_id: source_id.clone(),
            path: entry_path.to_string(),
            name: entry_path.to_string(),
            mime_type: "text/plain".to_string(),
            language: None,
            size_bytes: 5,
            modified_at: None,
            text: Some(format!("from:{}", self.provider)),
            line_count: Some(1),
            binary: false,
            too_large: false,
            max_text_bytes: Some(lattice_core::domain::file_edit::MAX_TEXT_BYTES as u64),
            root_path: None,
        })
    }

    async fn read_entry_bytes(
        &self,
        _source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<Vec<u8>> {
        Ok(format!("{}:{entry_path}", self.provider).into_bytes())
    }
}

#[async_trait]
impl CorpusSearchPort for StubProvider {
    fn provider_id(&self) -> &'static str {
        self.provider
    }

    async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto> {
        Ok(CorpusSearchPageDto {
            source_id: req.source_id.clone(),
            hits: vec![CorpusSearchHitDto {
                source_id: req.source_id.clone(),
                path: "matched.md".into(),
                name: "matched.md".into(),
                language: Some("markdown".into()),
                start_line: Some(1),
                end_line: Some(3),
                snippet: format!("{}:{}", self.provider, req.query),
                score: 1.0,
                match_kind: CorpusSearchMatchKind::Lexical,
            }],
            next_cursor: None,
            index_state: CorpusIndexState::Indexed,
            truncated: false,
        })
    }
}

#[async_trait]
impl CorpusActionPort for StubProvider {
    fn provider_id(&self) -> &'static str {
        self.provider
    }

    async fn reveal_entry(&self, source_id: &CorpusSourceId, entry_path: &str) -> Result<()> {
        self.revealed
            .lock()
            .push((source_id.to_string(), entry_path.to_string()));
        Ok(())
    }
}

fn stub_source(
    provider: &str,
    key: &str,
    name: &str,
    pinned: bool,
    last_activity_at: &str,
    capabilities: CorpusCapabilities,
) -> CorpusSourceDto {
    CorpusSourceDto {
        id: CorpusSourceId::new(provider, key).unwrap(),
        provider: provider.into(),
        name: name.into(),
        display_path: format!("/tmp/{name}"),
        root_path: capabilities
            .open_in_explorer
            .then(|| format!("/tmp/{name}")),
        exists: true,
        pinned,
        entry_count: 3,
        last_activity_at: Some(last_activity_at.into()),
        index_status: CorpusIndexSummaryDto {
            state: CorpusIndexState::Indexed,
            files_total: 3,
            files_indexed: 3,
            passages_total: 6,
            passages_embedded: 6,
            eta_seconds: None,
            message: None,
        },
        capabilities,
    }
}

fn test_capabilities(in_vault_search: bool) -> CorpusCapabilities {
    CorpusCapabilities {
        browseable: true,
        readable: true,
        searchable: true,
        in_vault_search,
        open_in_explorer: true,
        reveal_in_file_manager: true,
        supports_collections: in_vault_search,
        supports_spaces: in_vault_search,
        supports_neighborhood: in_vault_search,
        has_web_items: false,
        renamable: in_vault_search,
        deletable: in_vault_search,
    }
}

struct FailingCatalog {
    provider: &'static str,
    raw_error: &'static str,
}

#[async_trait]
impl CorpusCatalogPort for FailingCatalog {
    fn provider_id(&self) -> &'static str {
        self.provider
    }

    async fn list_sources(&self) -> Result<Vec<CorpusSourceDto>> {
        Err(AppError::Database(self.raw_error.into()))
    }
}

#[tokio::test]
async fn composite_service_aggregates_orders_and_dispatches_by_provider() {
    let lib_provider = Arc::new(StubProvider::new(
        "library",
        vec![
            stub_source(
                "library",
                "older",
                "Older",
                false,
                "2026-01-01T00:00:00Z",
                test_capabilities(true),
            ),
            stub_source(
                "library",
                "newer",
                "Newer",
                false,
                "2026-02-01T00:00:00Z",
                test_capabilities(true),
            ),
        ],
        vec!["a.md".into(), "b.md".into(), "c.md".into()],
    ));
    let exp_provider = Arc::new(StubProvider::new(
        "explorer",
        vec![
            stub_source(
                "explorer",
                "recent",
                "Recent",
                false,
                "2026-03-01T00:00:00Z",
                test_capabilities(false),
            ),
            stub_source(
                "explorer",
                "pinned",
                "Pinned",
                true,
                "2026-01-01T00:00:00Z",
                test_capabilities(false),
            ),
        ],
        vec!["src/lib.rs".into()],
    ));

    let mut service = CompositeCorpusService::new();
    service.register_provider(Arc::clone(&lib_provider));
    service.register_provider(Arc::clone(&exp_provider));

    // Ordering: provider group order (library then explorer), pinned first, then last_activity_at desc.
    let listed = service.list_sources().await.unwrap();
    assert!(listed.provider_errors.is_empty());
    let sources = listed.sources;
    let ids: Vec<&str> = sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "library:newer",
            "library:older",
            "explorer:pinned",
            "explorer:recent",
        ]
    );
    assert!(sources[0].capabilities.in_vault_search);
    assert!(!sources[2].capabilities.in_vault_search);

    // Multi-page cursor completeness.
    let lib_id = CorpusSourceId::new("library", "newer").unwrap();
    let mut collected = Vec::new();
    let mut cursor = None;
    loop {
        let page = service
            .list_entries(&CorpusListRequestDto {
                source_id: lib_id.clone(),
                parent_path: String::new(),
                mode: CorpusListMode::Flat,
                query: None,
                extension: None,
                cursor,
                page_size: Some(2),
            })
            .await
            .unwrap();
        collected.extend(page.entries.into_iter().map(|e| e.path));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(collected, vec!["a.md", "b.md", "c.md"]);

    // Dispatch by provider for read, bytes, search, and reveal.
    let exp_id = CorpusSourceId::new("explorer", "pinned").unwrap();
    let content = service.read_entry(&exp_id, "src/lib.rs").await.unwrap();
    assert_eq!(content.text.as_deref(), Some("from:explorer"));
    let bytes = service.read_entry_bytes(&lib_id, "a.md").await.unwrap();
    assert_eq!(bytes, b"library:a.md");
    let search_page = service
        .search(&CorpusSearchRequestDto {
            source_id: exp_id.clone(),
            query: "retry".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(10),
        })
        .await
        .unwrap();
    assert_eq!(search_page.hits[0].snippet, "explorer:retry");
    service.reveal_entry(&exp_id, "src/lib.rs").await.unwrap();
    assert_eq!(
        exp_provider.revealed.lock().as_slice(),
        &[("explorer:pinned".to_string(), "src/lib.rs".to_string())]
    );
}

#[tokio::test]
async fn composite_service_returns_not_found_for_unknown_provider() {
    let service = CompositeCorpusService::new();
    let unknown = CorpusSourceId::new("ghost", "1234").unwrap();

    assert!(matches!(
        service
            .list_entries(&CorpusListRequestDto {
                source_id: unknown.clone(),
                parent_path: String::new(),
                mode: CorpusListMode::Flat,
                query: None,
                extension: None,
                cursor: None,
                page_size: Some(10),
            })
            .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        service.read_entry(&unknown, "README.md").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        service.read_entry_bytes(&unknown, "README.md").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        service
            .search(&CorpusSearchRequestDto {
                source_id: unknown.clone(),
                query: "hello".into(),
                path_prefix: None,
                cursor: None,
                page_size: Some(10),
            })
            .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        service.reveal_entry(&unknown, "README.md").await,
        Err(AppError::NotFound(_))
    ));
}

struct NoopEmbedderSource;

#[async_trait]
impl EmbedderSource for NoopEmbedderSource {
    async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
        None
    }
}

struct RecordingFileSystem {
    revealed: Mutex<Vec<PathBuf>>,
}

impl RecordingFileSystem {
    fn new() -> Self {
        Self {
            revealed: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl FileSystemPort for RecordingFileSystem {
    async fn open_file(&self, _path: &Path) -> Result<()> {
        Ok(())
    }
    async fn show_in_folder(&self, path: &Path) -> Result<()> {
        self.revealed.lock().push(path.to_path_buf());
        Ok(())
    }
    async fn file_exists(&self, path: &Path) -> Result<bool> {
        Ok(path.exists())
    }
    async fn is_directory(&self, path: &Path) -> Result<bool> {
        Ok(path.is_dir())
    }
    async fn create_directory_all(&self, _path: &Path) -> Result<()> {
        Ok(())
    }
    async fn list_directory(&self, _path: &Path) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn explorer_adapter_enforces_registry_trust_boundary_pagination_fts_and_symlink_containment()
{
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("project");
    let outside_dir = canonical_temp.join("secret");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(repo_dir.join("src")).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(repo_dir.join("README.md"), "# Project\nhello world\n").unwrap();
    std::fs::write(
        repo_dir.join("src/retry.rs"),
        "pub fn retry_policy() {\n    backoff();\n}\n",
    )
    .unwrap();
    std::fs::write(outside_dir.join("secret.txt"), "top secret").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside_dir.join("secret.txt"),
        repo_dir.join("escape_link.txt"),
    )
    .unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(&db, &root_str, "My Project", "2026-04-01T10:00:00.000Z")
        .await
        .unwrap();

    // Populate a closed passage_index store for this folder.
    let index_dir = explorer_store::index_dir(&base_index_dir, &repo_dir);
    let store = PassageStore::open(&index_dir).await.unwrap();
    store
        .set_meta(explorer_store::META_ROOT, &root_str)
        .await
        .unwrap();
    store
        .set_meta(explorer_store::META_COMPLETE, "1")
        .await
        .unwrap();
    store
        .replace(
            "README.md",
            &explorer_store::file_stamp(22, 1_700_000_000_000_000_000),
            "h1",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "README.md:1-2\n# Project\nhello world".into(),
            }],
        )
        .await
        .unwrap();
    store
        .replace(
            "src/retry.rs",
            &explorer_store::file_stamp(41, 1_700_000_100_000_000_000),
            "h2",
            &[NewPassage {
                start: 1,
                end: 3,
                text: "src/retry.rs:1-3\npub fn retry_policy() {\n    backoff();\n}".into(),
            }],
        )
        .await
        .unwrap();
    store.close().await;

    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 4,
                save_every: 8,
            },
            debounce: Duration::from_millis(100),
        },
        Arc::new(NoopEmbedderSource),
        Arc::new(HybridSearchUseCaseFactory),
        JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(50)),
        Arc::default(),
        Arc::default(),
    );
    let fs = Arc::new(RecordingFileSystem::new());
    let adapter = Arc::new(ExplorerCorpusAdapter::new(
        db.clone(),
        Arc::clone(&manager),
        Arc::clone(&fs) as Arc<dyn FileSystemPort>,
    ));

    let mut service = CompositeCorpusService::new();
    service.register_provider(Arc::clone(&adapter));

    // 1. Catalog lists the registered folder with exact capability invariants.
    let listed = service.list_sources().await.unwrap();
    assert!(listed.provider_errors.is_empty());
    let sources = listed.sources;
    assert_eq!(sources.len(), 1);
    let source = &sources[0];
    assert_eq!(
        source.id,
        CorpusSourceId::from_canonical_root("explorer", &root_str)
    );
    assert_eq!(source.name, "My Project");
    assert_eq!(source.entry_count, 2);
    assert!(!source.capabilities.in_vault_search);
    assert!(source.capabilities.open_in_explorer);
    assert!(source.capabilities.reveal_in_file_manager);
    assert!(!source.capabilities.renamable);
    assert!(!source.capabilities.deletable);

    // 2. Unknown / unlisted source ID is rejected with NotFound.
    let unlisted = CorpusSourceId::from_canonical_root("explorer", &outside_dir.to_string_lossy());
    assert!(matches!(
        service.read_entry(&unlisted, "secret.txt").await,
        Err(AppError::NotFound(_))
    ));

    // 3. Flat listing parses stamp size/modified_at and traverses cursors completely.
    let p1 = service
        .list_entries(&CorpusListRequestDto {
            source_id: source.id.clone(),
            parent_path: String::new(),
            mode: CorpusListMode::Flat,
            query: None,
            extension: None,
            cursor: None,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p1.entries.len(), 1);
    assert_eq!(p1.entries[0].path, "README.md");
    assert_eq!(p1.entries[0].size_bytes, Some(22));
    assert!(p1.entries[0].modified_at.is_some());
    assert_eq!(p1.total_estimate, Some(2));
    assert_eq!(p1.next_cursor.as_deref(), Some("README.md"));

    let p2 = service
        .list_entries(&CorpusListRequestDto {
            source_id: source.id.clone(),
            parent_path: String::new(),
            mode: CorpusListMode::Flat,
            query: None,
            extension: None,
            cursor: p1.next_cursor,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p2.entries.len(), 1);
    assert_eq!(p2.entries[0].path, "src/retry.rs");
    assert_eq!(p2.entries[0].language.as_deref(), Some("rust"));
    assert!(p2.next_cursor.is_none());

    // 4. Directory mode returns child directory with recursive entry count + immediate files.
    let dir_page = service
        .list_entries(&CorpusListRequestDto {
            source_id: source.id.clone(),
            parent_path: String::new(),
            mode: CorpusListMode::Directory,
            query: None,
            extension: None,
            cursor: None,
            page_size: Some(10),
        })
        .await
        .unwrap();
    assert_eq!(dir_page.entries.len(), 2);
    assert_eq!(dir_page.entries[0].kind, CorpusEntryKind::Directory);
    assert_eq!(dir_page.entries[0].name, "src");
    assert_eq!(dir_page.entries[0].child_count, Some(1));
    assert_eq!(dir_page.entries[1].kind, CorpusEntryKind::File);
    assert_eq!(dir_page.entries[1].path, "README.md");

    // 5. Text & binary reads succeed inside scope; path traversal & escaping symlinks fail.
    let content = service
        .read_entry(&source.id, "src/retry.rs")
        .await
        .unwrap();
    assert!(content.text.as_deref().unwrap().contains("retry_policy"));
    assert_eq!(content.language.as_deref(), Some("rust"));
    assert!(!content.binary);
    assert!(!content.too_large);
    assert_eq!(
        content.max_text_bytes,
        Some(lattice_core::domain::file_edit::MAX_TEXT_BYTES as u64)
    );

    let raw = service
        .read_entry_bytes(&source.id, "README.md")
        .await
        .unwrap();
    assert_eq!(raw, b"# Project\nhello world\n");

    assert!(matches!(
        service.read_entry(&source.id, "../secret/secret.txt").await,
        Err(AppError::PermissionDenied(_))
    ));
    #[cfg(unix)]
    assert!(matches!(
        service.read_entry(&source.id, "escape_link.txt").await,
        Err(AppError::PermissionDenied(_))
    ));

    // 6. Memory admission rejects raw byte reads that exceed available headroom.
    let tight_adapter =
        ExplorerCorpusAdapter::new(db, manager, Arc::clone(&fs) as Arc<dyn FileSystemPort>)
            .with_memory_probe(Arc::new(FixedMemoryProbe(Some(1))));
    assert!(matches!(
        tight_adapter
            .read_entry_bytes(&source.id, "README.md")
            .await,
        Err(AppError::InsufficientMemory(_))
    ));

    // 7. Closed-store FTS search returns Lexical hit without opening the folder.
    let search_page = service
        .search(&CorpusSearchRequestDto {
            source_id: source.id.clone(),
            query: "backoff".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(10),
        })
        .await
        .unwrap();
    assert_eq!(search_page.hits.len(), 1);
    assert_eq!(search_page.hits[0].path, "src/retry.rs");
    assert_eq!(
        search_page.hits[0].match_kind,
        CorpusSearchMatchKind::Lexical
    );
    assert_eq!(search_page.hits[0].start_line, Some(1));
    assert_eq!(search_page.hits[0].end_line, Some(3));
    assert!(!search_page.truncated);

    // 8. Reveal entry calls FileSystemPort::show_in_folder with canonical contained path.
    service
        .reveal_entry(&source.id, "src/retry.rs")
        .await
        .unwrap();
    assert_eq!(
        fs.revealed.lock().as_slice(),
        &[repo_dir.join("src/retry.rs")]
    );
}

#[tokio::test]
async fn composite_service_isolates_failing_catalog_provider() {
    let healthy = Arc::new(StubProvider::new(
        "explorer",
        vec![stub_source(
            "explorer",
            "ok",
            "Healthy Folder",
            false,
            "2026-04-01T00:00:00Z",
            test_capabilities(false),
        )],
        vec![],
    ));
    let failing = Arc::new(FailingCatalog {
        provider: "library",
        raw_error: "SQLITE_CORRUPT: /secret/path/lattice.db",
    });

    let mut mixed = CompositeCorpusService::new();
    mixed.register_catalog(failing.clone());
    mixed.register_catalog(healthy);

    let listed = mixed.list_sources().await.unwrap();
    assert_eq!(listed.sources.len(), 1);
    assert_eq!(listed.sources[0].id.as_str(), "explorer:ok");
    assert_eq!(listed.provider_errors.len(), 1);
    assert_eq!(listed.provider_errors[0].provider, "library");
    assert_eq!(listed.provider_errors[0].message, "Database error");
    assert!(
        !listed.provider_errors[0].message.contains("SQLITE_CORRUPT")
            && !listed.provider_errors[0].message.contains("/secret/path"),
        "raw internal database details must be sanitized, got: {}",
        listed.provider_errors[0].message
    );

    let mut all_failing = CompositeCorpusService::new();
    all_failing.register_catalog(failing);
    assert!(matches!(
        all_failing.list_sources().await,
        Err(AppError::Database(_))
    ));
}

#[tokio::test]
async fn explorer_adapter_search_keeps_stable_scores_and_paginates_path_hits_without_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(&repo_dir).unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(&db, &root_str, "Repo", "2026-04-01T10:00:00.000Z")
        .await
        .unwrap();

    let index_dir = explorer_store::index_dir(&base_index_dir, &repo_dir);
    let store = PassageStore::open(&index_dir).await.unwrap();
    store
        .set_meta(explorer_store::META_ROOT, &root_str)
        .await
        .unwrap();
    store
        .set_meta(explorer_store::META_COMPLETE, "1")
        .await
        .unwrap();
    // Three content hits with different term densities (including one whose
    // filename ALSO contains "needle") + two filename-only matches.
    store
        .replace(
            "a_high.rs",
            "10:1700000000000000000",
            "h1",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "a_high.rs:1-2\nneedle needle needle needle".into(),
            }],
        )
        .await
        .unwrap();
    store
        .replace(
            "b_needle_both.rs",
            "10:1700000000000000000",
            "h2",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "b_needle_both.rs:1-2\nneedle other filler words here".into(),
            }],
        )
        .await
        .unwrap();
    store
        .replace(
            "c_low.rs",
            "10:1700000000000000000",
            "h3",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "c_low.rs:1-2\nneedle plus many unrelated extra words padding length out"
                    .into(),
            }],
        )
        .await
        .unwrap();
    store
        .replace("needle_one.txt", "10:1700000000000000000", "h4", &[])
        .await
        .unwrap();
    store
        .replace("needle_two.txt", "10:1700000000000000000", "h5", &[])
        .await
        .unwrap();
    store.close().await;

    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 4,
                save_every: 8,
            },
            debounce: Duration::from_millis(100),
        },
        Arc::new(NoopEmbedderSource),
        Arc::new(HybridSearchUseCaseFactory),
        JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(50)),
        Arc::default(),
        Arc::default(),
    );
    let adapter = ExplorerCorpusAdapter::new(
        db,
        manager,
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    );
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Fetch all in one page vs page_size = 1 and assert identical ordering and scores.
    let single = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "needle".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(20),
        })
        .await
        .unwrap();
    assert!(!single.truncated);
    assert!(single.next_cursor.is_none());
    // 3 Path hits + all 3 Lexical content passages (including `b_needle_both.rs`).
    assert_eq!(single.hits.len(), 6);

    let mut paged = Vec::new();
    let mut cursor = None;
    let mut saw_fts_cursor = false;
    loop {
        let page = adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "needle".into(),
                path_prefix: None,
                cursor,
                page_size: Some(1),
            })
            .await
            .unwrap();
        assert!(!page.truncated);
        if page
            .next_cursor
            .as_deref()
            .is_some_and(|c| c.starts_with("f:"))
        {
            saw_fts_cursor = true;
        }
        paged.extend(page.hits);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(saw_fts_cursor, "closed-folder Phase 2 must emit f: cursors");

    assert_eq!(paged.len(), single.hits.len());
    for (p, s) in paged.iter().zip(single.hits.iter()) {
        assert_eq!(p.path, s.path);
        assert_eq!(p.match_kind, s.match_kind);
        assert!(
            (p.score - s.score).abs() < 1e-6,
            "score must be page-independent: paged={} single={}",
            p.score,
            s.score
        );
    }
    // Phase 1 (Path) hits come first in deterministic key order.
    let path_hits: Vec<&str> = paged
        .iter()
        .take(3)
        .map(|h| {
            assert_eq!(h.match_kind, CorpusSearchMatchKind::Path);
            h.path.as_str()
        })
        .collect();
    assert_eq!(
        path_hits,
        vec!["b_needle_both.rs", "needle_one.txt", "needle_two.txt"]
    );
    // Phase 2 (Lexical) hits follow and MUST still include `b_needle_both.rs`
    // alongside other content passages, with monotonically non-increasing scores in (0, 1).
    let lexical: Vec<&CorpusSearchHitDto> = paged.iter().skip(3).collect();
    assert_eq!(lexical.len(), 3);
    assert!(lexical
        .iter()
        .all(|h| h.match_kind == CorpusSearchMatchKind::Lexical));
    assert!(
        lexical.iter().any(|h| h.path == "b_needle_both.rs"),
        "content passages from filename-matched files must not be hidden"
    );
    assert!(lexical[0].score >= lexical[1].score);
    assert!(lexical[1].score >= lexical[2].score);
    assert!(lexical[0].score > 0.0 && lexical[0].score < 1.0);
}

struct FixedEmbedderSource(Arc<FakeEmbedder>);

#[async_trait]
impl EmbedderSource for FixedEmbedderSource {
    async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
        Some(Arc::clone(&self.0) as Arc<dyn EmbeddingPort>)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn explorer_adapter_search_continues_into_deduplicated_fts_past_max_search_top_k() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("open-repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("one.rs"), "pub fn alpha_token() {}\n").unwrap();
    std::fs::write(repo_dir.join("two.rs"), "pub fn alpha_token() {}\n").unwrap();
    std::fs::write(repo_dir.join("three.rs"), "pub fn alpha_token() {}\n").unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(&db, &root_str, "Open Repo", "2026-04-01T10:00:00.000Z")
        .await
        .unwrap();

    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(25));
    let embedder = FakeEmbedder::new("test-model");
    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 8,
                save_every: 8,
            },
            debounce: Duration::from_millis(50),
        },
        Arc::new(FixedEmbedderSource(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    assert!(failures.is_empty(), "{failures:?}");
    manager.open(&root_str).await.unwrap();
    manager.settled().await;
    assert!(manager.search_for(&repo_dir).await.is_some());

    let adapter = ExplorerCorpusAdapter::new(
        db,
        Arc::clone(&manager),
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    )
    .with_max_search_top_k(2);
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Page 1 (offset 0, page_size 1): 1 of 2 allowed -> cached hybrid snapshot cursor, not truncated yet.
    let p1 = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "alpha_token".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p1.hits.len(), 1);
    assert!(
        p1.next_cursor
            .as_deref()
            .is_some_and(|c| c.starts_with("h:") && c.ends_with(":1")),
        "expected hybrid snapshot cursor h:<id>:1, got {:?}",
        p1.next_cursor
    );
    assert!(!p1.truncated);

    // Page 2 (offset 1, page_size 1): reaches max_search_top_k = 2 while 3rd hit exists ->
    // falls through to deduplicated snapshot-backed FTS5 continuation (`hf:<id>:<off>`)
    // instead of truncating!
    let p2 = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "alpha_token".into(),
            path_prefix: None,
            cursor: p1.next_cursor,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p2.hits.len(), 1);
    assert!(
        p2.next_cursor
            .as_deref()
            .is_some_and(|c| c.starts_with("hf:")),
        "expected deduplicated FTS continuation cursor hf:<id>:<off>, got {:?}",
        p2.next_cursor
    );
    assert!(!p2.truncated);

    // Page 3 (deduplicated FTS5 continuation): returns the remaining unseen 3rd hit
    // with zero duplicates, zero skips, and no trailing empty page.
    let p3 = adapter
        .search(&CorpusSearchRequestDto {
            source_id,
            query: "alpha_token".into(),
            path_prefix: None,
            cursor: p2.next_cursor,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p3.hits.len(), 1);
    assert!(p3.next_cursor.is_none());
    assert!(!p3.truncated);

    let mut returned_paths: Vec<String> = [p1.hits, p2.hits, p3.hits]
        .into_iter()
        .flatten()
        .map(|h| h.path)
        .collect();
    returned_paths.sort();
    assert_eq!(returned_paths, vec!["one.rs", "three.rs", "two.rs"]);

    manager.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn explorer_adapter_open_folder_search_paginates_stably_with_exact_cross_phase_dedup() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("open-stable-repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(repo_dir.join("src")).unwrap();
    std::fs::create_dir_all(repo_dir.join("docs")).unwrap();

    // 3 filename matches (exact page_size = 3 boundary!):
    // - binary/zero-passage file
    // - dual match (both filename AND content contain "beacon")
    // - third filename-only file
    std::fs::write(repo_dir.join("beacon_binary.bin"), [0u8, 1, 2, 3, 4]).unwrap();
    std::fs::write(
        repo_dir.join("beacon_dual.rs"),
        "pub fn beacon() { /* beacon beacon beacon */ }\n",
    )
    .unwrap();
    std::fs::write(
        repo_dir.join("beacon_plain.md"),
        "# Unrelated title\njust prose with no target token\n",
    )
    .unwrap();

    // 9 content-only files with distinct densities of "beacon" so multi-page
    // hybrid pagination spans 4 total pages at page_size = 3.
    for i in 1..=9 {
        let repeated = "beacon ".repeat(10 - i);
        let padding = "filler ".repeat(i * 3);
        std::fs::write(
            repo_dir.join(format!("src/module_{i:02}.rs")),
            format!("pub fn handler_{i}() {{ /* {repeated}{padding} */ }}\n"),
        )
        .unwrap();
    }

    // Scoped prefix test file: path starts with `docs/`, content mentions `docs`.
    std::fs::write(
        repo_dir.join("docs/guide.md"),
        "# Architecture\nThe docs describe every invariant clearly.\n",
    )
    .unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(
        &db,
        &root_str,
        "Open Stable Repo",
        "2026-04-01T10:00:00.000Z",
    )
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(25));
    let embedder = FakeEmbedder::new("test-model");
    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 16,
                save_every: 16,
            },
            debounce: Duration::from_millis(50),
        },
        Arc::new(FixedEmbedderSource(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    assert!(failures.is_empty(), "{failures:?}");
    manager.open(&root_str).await.unwrap();
    manager.settled().await;
    assert!(manager.search_for(&repo_dir).await.is_some());

    let adapter = ExplorerCorpusAdapter::new(
        db.clone(),
        Arc::clone(&manager),
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    );
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Paginate all pages with page_size = 3.
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    let mut first_hybrid_cursor: Option<String> = None;
    loop {
        let page = adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "beacon".into(),
                path_prefix: None,
                cursor: cursor.clone(),
                page_size: Some(3),
            })
            .await
            .unwrap();
        assert!(!page.truncated);
        if first_hybrid_cursor.is_none()
            && page
                .next_cursor
                .as_deref()
                .is_some_and(|c| c.starts_with("h:"))
        {
            first_hybrid_cursor = page.next_cursor.clone();
        }
        cursor = page.next_cursor.clone();
        pages.push(page);
        if cursor.is_none() {
            break;
        }
    }

    // Expect at least 4 pages: page 1 = 3 Path hits (exact page boundary -> cursor "c:0"),
    // pages 2+ = Hybrid content hits (3 per page, zero duplicates).
    assert!(
        pages.len() >= 4,
        "expected at least 4 pages at page_size=3, got {}",
        pages.len()
    );
    assert_eq!(pages[0].next_cursor.as_deref(), Some("c:0"));
    assert_eq!(
        pages[0]
            .hits
            .iter()
            .map(|h| (h.path.as_str(), h.match_kind))
            .collect::<Vec<_>>(),
        vec![
            ("beacon_binary.bin", CorpusSearchMatchKind::Path),
            ("beacon_dual.rs", CorpusSearchMatchKind::Path),
            ("beacon_plain.md", CorpusSearchMatchKind::Path),
        ]
    );

    // Verify zero overlap across pages and that `beacon_dual.rs` appears as both
    // a Phase 1 filename hit AND a Phase 2 content passage hit.
    let mut seen_keys = std::collections::HashSet::new();
    let mut hybrid_hits = Vec::new();
    let mut hybrid_snapshot_ids = std::collections::HashSet::new();
    for (page_idx, page) in pages.iter().enumerate() {
        if let Some(raw_cursor) = page.next_cursor.as_deref() {
            if let Some(rest) = raw_cursor.strip_prefix("h:") {
                let id_str = rest.split_once(':').unwrap().0;
                hybrid_snapshot_ids.insert(id_str.to_string());
            }
        }
        for hit in &page.hits {
            assert!(
                seen_keys.insert((
                    hit.path.clone(),
                    hit.match_kind,
                    hit.start_line,
                    hit.end_line
                )),
                "duplicate hit across pages: {:?}",
                hit.path
            );
            if page_idx >= 1 {
                assert_eq!(hit.match_kind, CorpusSearchMatchKind::Hybrid);
                hybrid_hits.push(hit.clone());
            }
        }
    }
    assert_eq!(
        hybrid_snapshot_ids.len(),
        1,
        "all hybrid pages must reuse the exact same snapshot_id, got {hybrid_snapshot_ids:?}"
    );
    assert!(
        hybrid_hits.iter().any(|h| h.path == "beacon_dual.rs"),
        "content passages from filename-matched beacon_dual.rs must appear in Phase 2"
    );
    assert!(
        hybrid_hits.len() >= 10,
        "expected at least 10 hybrid hits (beacon_dual + 9 modules), got {}",
        hybrid_hits.len()
    );
    for i in 1..=9 {
        let expected_path = format!("src/module_{i:02}.rs");
        assert!(
            hybrid_hits.iter().any(|h| h.path == expected_path),
            "missing expected hybrid hit {expected_path}"
        );
    }

    // Progressive grow-on-demand test: page_size = 1 over 10 hybrid passages
    // starts with initial_window = 4, grows seamlessly past page 4 under the
    // EXACT SAME snapshot_id, and preserves identical scores/order for pages 1..4.
    let mut one_by_one = Vec::new();
    let mut one_cursor: Option<String> = Some("c:0".into());
    let mut one_snapshot_id: Option<String> = None;
    loop {
        let page = adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "beacon".into(),
                path_prefix: None,
                cursor: one_cursor,
                page_size: Some(1),
            })
            .await
            .unwrap();
        assert!(!page.truncated);
        if let Some(raw_cursor) = page.next_cursor.as_deref() {
            let rest = raw_cursor
                .strip_prefix("h:")
                .expect("expected h:<id>:<offset> cursor");
            let id_str = rest.split_once(':').unwrap().0.to_string();
            if let Some(expected_id) = one_snapshot_id.as_ref() {
                assert_eq!(
                    &id_str, expected_id,
                    "progressive grow must preserve the same snapshot_id"
                );
            } else {
                one_snapshot_id = Some(id_str);
            }
        }
        one_by_one.extend(page.hits);
        one_cursor = page.next_cursor;
        if one_cursor.is_none() {
            break;
        }
    }
    assert!(one_by_one.len() >= 10);
    let mut one_seen = std::collections::HashSet::new();
    for hit in &one_by_one {
        assert!(
            one_seen.insert((hit.path.clone(), hit.start_line, hit.end_line)),
            "duplicate hit during progressive grow: {}",
            hit.path
        );
    }
    for (p, ref_hit) in one_by_one.iter().take(4).zip(hybrid_hits.iter().take(4)) {
        assert_eq!(p.path, ref_hit.path);
        assert!((p.score - ref_hit.score).abs() < 1e-6);
    }

    // Hybrid scores are monotonically non-increasing across pages and match a single-page fetch.
    for pair in hybrid_hits.windows(2) {
        assert!(
            pair[0].score >= pair[1].score,
            "hybrid scores must be monotonically non-increasing: {} < {}",
            pair[0].score,
            pair[1].score
        );
    }
    let single = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "beacon".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(50),
        })
        .await
        .unwrap();
    let single_hybrid: Vec<&CorpusSearchHitDto> = single
        .hits
        .iter()
        .filter(|h| h.match_kind == CorpusSearchMatchKind::Hybrid)
        .collect();
    assert_eq!(single_hybrid.len(), hybrid_hits.len());
    for (p, s) in hybrid_hits.iter().zip(single_hybrid.iter()) {
        assert_eq!(p.path, s.path);
        assert!(
            (p.score - s.score).abs() < 1e-6,
            "snapshot scores must match single-page fetch: {} vs {}",
            p.score,
            s.score
        );
    }

    // Scoped path_prefix = "docs" with query = "docs" must NOT exclude `docs/guide.md`.
    let scoped = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "docs".into(),
            path_prefix: Some("docs".into()),
            cursor: None,
            page_size: Some(10),
        })
        .await
        .unwrap();
    assert!(
        scoped
            .hits
            .iter()
            .any(|h| h.path == "docs/guide.md" && h.match_kind == CorpusSearchMatchKind::Hybrid),
        "docs/guide.md must be returned as a content hit under path_prefix='docs', got {:?}",
        scoped.hits
    );

    // Forged and mismatched `h:<snapshot_id>:<offset>` cursors return InvalidInput.
    let forged = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "beacon".into(),
            path_prefix: None,
            cursor: Some("h:999999:0".into()),
            page_size: Some(3),
        })
        .await;
    assert!(matches!(forged, Err(AppError::InvalidInput(_))));

    let valid_h_cursor = first_hybrid_cursor.expect("expected a live hybrid snapshot cursor");
    let mismatched = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "different_query".into(),
            path_prefix: None,
            cursor: Some(valid_h_cursor),
            page_size: Some(3),
        })
        .await;
    assert!(matches!(mismatched, Err(AppError::InvalidInput(_))));

    // Evicted `h:` cursor MUST return "Search session expired" even while the folder IS OPEN.
    let tight_cache_adapter = ExplorerCorpusAdapter::new(
        db,
        Arc::clone(&manager),
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    )
    .with_max_cache_bytes(450);
    let open_p1 = tight_cache_adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "beacon".into(),
            path_prefix: None,
            cursor: Some("c:0".into()),
            page_size: Some(1),
        })
        .await
        .unwrap();
    let live_open_cursor = open_p1
        .next_cursor
        .expect("expected cached h: cursor from open-folder search");
    assert!(live_open_cursor.starts_with("h:"));
    // Confirm the snapshot is genuinely cached and usable before eviction.
    let open_p2 = tight_cache_adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "beacon".into(),
            path_prefix: None,
            cursor: Some(live_open_cursor),
            page_size: Some(1),
        })
        .await
        .unwrap();
    let evicted_open_cursor = open_p2
        .next_cursor
        .expect("expected page-2 h: cursor before eviction");
    // Fresh searches evict the first snapshot from the 450-byte budget while folder stays open.
    for _ in 0..2 {
        let _ = tight_cache_adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "beacon".into(),
                path_prefix: None,
                cursor: Some("c:0".into()),
                page_size: Some(1),
            })
            .await
            .unwrap();
    }
    match tight_cache_adapter
        .search(&CorpusSearchRequestDto {
            source_id,
            query: "beacon".into(),
            path_prefix: None,
            cursor: Some(evicted_open_cursor),
            page_size: Some(1),
        })
        .await
    {
        Err(AppError::InvalidInput(msg)) => {
            assert!(
                msg.contains("Search session expired"),
                "expected expired session error while folder is open, got: {msg}"
            );
        }
        other => panic!("expected InvalidInput for evicted open-folder cursor, got {other:?}"),
    }

    manager.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn explorer_adapter_rejects_unknown_or_evicted_hybrid_cursor_on_closed_folder() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("closed-cursor-repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("one.rs"), "pub fn delta_token() {}\n").unwrap();
    std::fs::write(repo_dir.join("two.rs"), "pub fn delta_token() {}\n").unwrap();
    std::fs::write(repo_dir.join("three.rs"), "pub fn delta_token() {}\n").unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(
        &db,
        &root_str,
        "Closed Cursor Repo",
        "2026-04-01T10:00:00.000Z",
    )
    .await
    .unwrap();

    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(25));
    let embedder = FakeEmbedder::new("test-model");
    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 8,
                save_every: 8,
            },
            debounce: Duration::from_millis(50),
        },
        Arc::new(FixedEmbedderSource(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    assert!(failures.is_empty(), "{failures:?}");
    manager.open(&root_str).await.unwrap();
    manager.settled().await;
    assert!(manager.search_for(&repo_dir).await.is_some());

    let adapter = ExplorerCorpusAdapter::new(
        db,
        Arc::clone(&manager),
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    )
    .with_max_cache_bytes(450);
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Mint a hybrid snapshot cursor while the folder is open.
    let first = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "delta_token".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(1),
        })
        .await
        .unwrap();
    let live_cursor = first
        .next_cursor
        .expect("expected cached hybrid snapshot cursor from open-folder search");
    assert!(live_cursor.starts_with("h:"));
    // Confirm the snapshot is genuinely cached and usable before eviction.
    let second = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "delta_token".into(),
            path_prefix: None,
            cursor: Some(live_cursor),
            page_size: Some(1),
        })
        .await
        .unwrap();
    let evicted_cursor = second
        .next_cursor
        .expect("expected page-2 hybrid snapshot cursor before eviction");

    // Evict that snapshot from the byte-budgeted LRU cache.
    for _ in 0..3 {
        let _ = adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "delta_token".into(),
                path_prefix: None,
                cursor: None,
                page_size: Some(1),
            })
            .await
            .unwrap();
    }

    // Close the folder so `manager.search_for(&repo_dir)` returns `None`.
    manager.close().await;
    assert!(manager.search_for(&repo_dir).await.is_none());

    // An evicted hybrid cursor must fail with InvalidInput instead of falling through to FTS5.
    let evicted = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "delta_token".into(),
            path_prefix: None,
            cursor: Some(evicted_cursor),
            page_size: Some(1),
        })
        .await;
    match evicted {
        Err(AppError::InvalidInput(message)) => {
            assert!(
                message.contains("Search session expired"),
                "unexpected error message: {message}"
            );
        }
        other => panic!("expected InvalidInput for evicted hybrid cursor, got {other:?}"),
    }

    // An unknown hybrid cursor against a closed folder must also fail with InvalidInput.
    let unknown = adapter
        .search(&CorpusSearchRequestDto {
            source_id,
            query: "delta_token".into(),
            path_prefix: None,
            cursor: Some("h:999999:1".into()),
            page_size: Some(1),
        })
        .await;
    assert!(matches!(unknown, Err(AppError::InvalidInput(_))));

    manager.shutdown().await;
}

#[tokio::test]
async fn explorer_adapter_search_matches_basename_by_default_and_never_hides_content_passages() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("auth-repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(repo_dir.join("src/auth")).unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(&db, &root_str, "Auth Repo", "2026-04-01T10:00:00.000Z")
        .await
        .unwrap();

    let index_dir = explorer_store::index_dir(&base_index_dir, &repo_dir);
    let store = PassageStore::open(&index_dir).await.unwrap();
    store
        .set_meta(explorer_store::META_ROOT, &root_str)
        .await
        .unwrap();
    store
        .set_meta(explorer_store::META_COMPLETE, "1")
        .await
        .unwrap();
    store
        .replace(
            "src/auth/login.rs",
            "10:1700000000000000000",
            "h1",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "src/auth/login.rs:1-2\npub fn login() { // auth token verification }".into(),
            }],
        )
        .await
        .unwrap();
    store
        .replace(
            "src/auth.rs",
            "10:1700000000000000000",
            "h2",
            &[NewPassage {
                start: 1,
                end: 2,
                text: "src/auth.rs:1-2\npub mod auth; // auth entry point".into(),
            }],
        )
        .await
        .unwrap();
    store.close().await;

    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 4,
                save_every: 8,
            },
            debounce: Duration::from_millis(100),
        },
        Arc::new(NoopEmbedderSource),
        Arc::new(HybridSearchUseCaseFactory),
        JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(50)),
        Arc::default(),
        Arc::default(),
    );
    let adapter = ExplorerCorpusAdapter::new(
        db,
        manager,
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    );
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Querying "auth" matches `src/auth.rs` as a filename hit (NOT `src/auth/login.rs`),
    // AND returns content passages from BOTH `src/auth/login.rs` and `src/auth.rs`.
    let auth_page = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "auth".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(20),
        })
        .await
        .unwrap();
    let path_hits: Vec<&str> = auth_page
        .hits
        .iter()
        .filter(|h| h.match_kind == CorpusSearchMatchKind::Path)
        .map(|h| h.path.as_str())
        .collect();
    assert_eq!(path_hits, vec!["src/auth.rs"]);
    let content_paths: std::collections::HashSet<&str> = auth_page
        .hits
        .iter()
        .filter(|h| h.match_kind == CorpusSearchMatchKind::Lexical)
        .map(|h| h.path.as_str())
        .collect();
    assert!(
        content_paths.contains("src/auth/login.rs"),
        "expected passage from src/auth/login.rs, got {content_paths:?}"
    );
    assert!(
        content_paths.contains("src/auth.rs"),
        "expected passage from src/auth.rs, got {content_paths:?}"
    );

    // Querying "auth/login" explicitly matches the relative path `src/auth/login.rs`.
    let slash_page = adapter
        .search(&CorpusSearchRequestDto {
            source_id,
            query: "auth/login".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(20),
        })
        .await
        .unwrap();
    assert!(slash_page
        .hits
        .iter()
        .any(|h| h.path == "src/auth/login.rs" && h.match_kind == CorpusSearchMatchKind::Path));
}

#[tokio::test(flavor = "multi_thread")]
async fn explorer_adapter_keeps_fts_cursor_isolated_when_folder_opens_and_rejects_nonzero_c_cursor()
{
    let temp = tempfile::tempdir().unwrap();
    let canonical_temp = std::fs::canonicalize(temp.path()).unwrap();
    let repo_dir = canonical_temp.join("fts-iso-repo");
    let base_index_dir = canonical_temp.join("data").join("folder-index");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(
        repo_dir.join("one.rs"),
        "pub fn isolate_token() { /* isolate_token isolate_token */ }\n",
    )
    .unwrap();
    std::fs::write(
        repo_dir.join("two.rs"),
        "pub fn isolate_token() { /* isolate_token */ }\n",
    )
    .unwrap();
    std::fs::write(repo_dir.join("three.rs"), "pub fn isolate_token() {}\n").unwrap();

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let root_str = repo_dir.to_string_lossy().into_owned();
    explorer_repo::record_folder_opened(&db, &root_str, "FTS Iso Repo", "2026-04-01T10:00:00.000Z")
        .await
        .unwrap();

    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(25));
    let embedder = FakeEmbedder::new("test-model");
    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base_index_dir,
            home: Some(canonical_temp.join("fake-home")),
            limits: Limits {
                batch_size: 8,
                save_every: 8,
            },
            debounce: Duration::from_millis(50),
        },
        Arc::new(FixedEmbedderSource(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    assert!(failures.is_empty(), "{failures:?}");

    // Build the index, then close the folder so page 1 runs closed-store FTS5.
    manager.open(&root_str).await.unwrap();
    manager.settled().await;
    manager.close().await;
    assert!(manager.search_for(&repo_dir).await.is_none());

    let adapter = ExplorerCorpusAdapter::new(
        db,
        Arc::clone(&manager),
        Arc::new(RecordingFileSystem::new()) as Arc<dyn FileSystemPort>,
    );
    let source_id = CorpusSourceId::from_canonical_root("explorer", &root_str);

    // Non-zero `c:1` cursor is rejected with InvalidInput.
    assert!(matches!(
        adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "isolate_token".into(),
                path_prefix: None,
                cursor: Some("c:1".into()),
                page_size: Some(1),
            })
            .await,
        Err(AppError::InvalidInput(_))
    ));

    // Page 1 while closed yields `f:1`.
    let p1 = adapter
        .search(&CorpusSearchRequestDto {
            source_id: source_id.clone(),
            query: "isolate_token".into(),
            path_prefix: None,
            cursor: None,
            page_size: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(p1.hits.len(), 1);
    assert_eq!(p1.hits[0].match_kind, CorpusSearchMatchKind::Lexical);
    assert_eq!(p1.next_cursor.as_deref(), Some("f:1"));

    // Open the folder between pages so `manager.search_for(&repo_dir)` becomes `Some`.
    manager.open(&root_str).await.unwrap();
    manager.settled().await;
    assert!(manager.search_for(&repo_dir).await.is_some());

    // Continuing with `f:1` MUST stay on closed-store FTS5 with zero duplicates or skips.
    let mut all_paths = vec![p1.hits[0].path.clone()];
    let mut cursor = p1.next_cursor;
    while let Some(next) = cursor {
        assert!(next.starts_with("f:"), "expected f: cursor, got {next}");
        let page = adapter
            .search(&CorpusSearchRequestDto {
                source_id: source_id.clone(),
                query: "isolate_token".into(),
                path_prefix: None,
                cursor: Some(next),
                page_size: Some(1),
            })
            .await
            .unwrap();
        assert_eq!(page.hits.len(), 1);
        assert_eq!(page.hits[0].match_kind, CorpusSearchMatchKind::Lexical);
        all_paths.push(page.hits[0].path.clone());
        cursor = page.next_cursor;
    }
    all_paths.sort();
    assert_eq!(all_paths, vec!["one.rs", "three.rs", "two.rs"]);

    manager.shutdown().await;
}
