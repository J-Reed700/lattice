use super::service::CompositeCorpusService;
use crate::features::explorer::corpus_adapter::ExplorerCorpusAdapter;
use crate::features::explorer::index::manager::{FolderIndexManager, ManagerConfig};
use crate::features::explorer::index::run::Limits;
use crate::features::explorer::index::store as explorer_store;
use crate::features::explorer::repository as explorer_repo;
use crate::features::search::trait_def::HybridSearchUseCaseFactory;
use crate::infrastructure::passage_index::chunking::NewPassage;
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
                CorpusCapabilities::library_folder(true, true),
            ),
            stub_source(
                "library",
                "newer",
                "Newer",
                false,
                "2026-02-01T00:00:00Z",
                CorpusCapabilities::library_folder(true, true),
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
                CorpusCapabilities::explorer(true),
            ),
            stub_source(
                "explorer",
                "pinned",
                "Pinned",
                true,
                "2026-01-01T00:00:00Z",
                CorpusCapabilities::explorer(true),
            ),
        ],
        vec!["src/lib.rs".into()],
    ));

    let mut service = CompositeCorpusService::new();
    service.register_provider(Arc::clone(&lib_provider));
    service.register_provider(Arc::clone(&exp_provider));

    // Ordering: provider group order (library then explorer), pinned first, then last_activity_at desc.
    let sources = service.list_sources().await.unwrap();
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
                sort_field: None,
                sort_order: None,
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
                sort_field: None,
                sort_order: None,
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
    let sources = service.list_sources().await.unwrap();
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
            sort_field: None,
            sort_order: None,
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
            sort_field: None,
            sort_order: None,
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
            sort_field: None,
            sort_order: None,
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
