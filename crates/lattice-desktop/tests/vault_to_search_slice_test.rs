//! Vertical-slice integration tests from the on-disk markdown vault to hybrid search.
//!
//! Exercises the real vault pipeline end-to-end:
//! - On-disk `<vault>/notes/<id>.md` files with YAML frontmatter and Obsidian wikilinks
//! - `rescan_vault` and `VaultWatcherHandle` (`notify` filesystem watcher)
//! - `start_vault_writer` durable outbox worker + `WriteSuppressionRegistry`
//! - `NoteIndexSinkAdapter` -> `IndexFileUseCase` / `DeleteDocumentUseCase`
//! - Migrated SQLite (`daily_notes_workspace`, `vault_write_outbox`, `vault_note_documents`,
//!   `documents`, `text_chunks`, `text_embeddings`, `chunks_fts`, `chunks_trigram`)
//! - Persistent `USearchVectorIndex` + `SqliteTextSearch` + `HybridSearchUseCase`

#[path = "common/slice_helpers.rs"]
mod slice_helpers;

use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use lattice::features::embedding::repository::EmbeddingRepository;
use lattice::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
use lattice::features::indexing::engine::extraction::{ContentExtractor, ExtractionWorkers};
use lattice::features::indexing::engine::IndexingState;
use lattice::features::indexing::note_index_sink::{
    ChunkSizePreference, EmbeddingReadiness, FileIndexPipeline, NoteIndexSinkAdapter,
    NoteRemovalPipeline, VaultNoteDocumentRepo,
};
use lattice::features::indexing::use_cases::{DeleteDocumentUseCase, IndexFileUseCase};
use lattice::features::indexing::LibraryGc;
use lattice::features::search::engine::text_search::SqliteTextSearch;
use lattice::features::search::use_cases::HybridSearchUseCase;
use lattice::features::vault::watcher::{
    rescan_vault, AppHandleCell, RescanLock, RescanSummary, VaultWatcherHandle,
    WriteSuppressionRegistry,
};
use lattice::features::vault::writeback::{start_vault_writer, VaultWriterHandle};
use lattice::infrastructure::file_system::SecureFileStorage;
use lattice::infrastructure::persistence::repositories::{ChunkRepository, DocumentRepositoryImpl};
use lattice::infrastructure::security::FileAccessConfig;
use lattice::infrastructure::storage::{ContentAddressedStorage, FileIntents};
use lattice::infrastructure::vector_index::USearchVectorIndex;
use lattice_core::application::contracts::search::{SearchModeDto, SearchRequestDto};
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::ports::{
    ChunkRepositoryPort, ContentAddressedStoragePort, ContentExtractionPort, DocumentRepository,
    DocumentRepositoryPort, EmbeddingPort, EmbeddingRepositoryPort, FileStoragePort,
    SettingsReaderPort, TextSearchPort, VectorSearchPort,
};
use lattice_core::shared::error::Result as AppResult;
use lattice_core::shared::fs::SweepGate;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;
use slice_helpers::{HashedTextEmbedder, NonWebArchive, DEFAULT_EMBEDDING_DIM as EMBEDDING_DIM};
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const MODEL_IDENTITY: &str = "test-vault-hashed-ngram-384";

struct ReadyEmbedding;

#[async_trait]
impl EmbeddingReadiness for ReadyEmbedding {
    async fn ensure_ready(&self) -> AppResult<()> {
        Ok(())
    }
}

struct FixedChunkSize(u32);

#[async_trait]
impl ChunkSizePreference for FixedChunkSize {
    async fn chunk_size(&self) -> AppResult<u32> {
        Ok(self.0)
    }
}

struct FixedVaultSettings(SettingsDto);

#[async_trait]
impl SettingsReaderPort for FixedVaultSettings {
    async fn current_settings(&self) -> AppResult<SettingsDto> {
        Ok(self.0.clone())
    }
}

/// Real SQLite adapter for `vault_note_documents`, matching `ContainerVaultNoteDocuments`.
struct SqliteVaultNoteDocumentRepo(Database);

#[async_trait]
impl VaultNoteDocumentRepo for SqliteVaultNoteDocumentRepo {
    async fn find_document_id(&self, note_id: &str) -> AppResult<Option<String>> {
        let mut read = self.0.begin_read().await?;
        let doc_id = sqlx::query_scalar::<_, String>(
            "SELECT document_id FROM vault_note_documents WHERE note_id = ?",
        )
        .bind(note_id)
        .fetch_optional(&mut *read)
        .await?;
        read.commit().await?;
        Ok(doc_id)
    }

    async fn upsert_document_id(&self, note_id: &str, document_id: &str) -> AppResult<()> {
        let mut tx = self.0.begin_write().await?;
        sqlx::query(
            "INSERT INTO vault_note_documents (note_id, document_id) VALUES (?, ?) \
             ON CONFLICT(note_id) DO UPDATE SET document_id = excluded.document_id",
        )
        .bind(note_id)
        .bind(document_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn delete_mapping(&self, note_id: &str) -> AppResult<()> {
        let mut tx = self.0.begin_write().await?;
        sqlx::query("DELETE FROM vault_note_documents WHERE note_id = ?")
            .bind(note_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn format_vault_note(
    id: &str,
    title: &str,
    created_at: &str,
    updated_at: &str,
    tags: &[&str],
    body: &str,
) -> String {
    let tags_rendered = tags
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "---\n\
         id: {id}\n\
         title: \"{title}\"\n\
         created_at: {created_at}\n\
         updated_at: {updated_at}\n\
         tags: [{tags_rendered}]\n\
         aliases: [\"{title} Alias\"]\n\
         ---\n\n\
         {body}\n"
    )
}

struct VaultHarness {
    _temp_dir: TempDir,
    vault_root: PathBuf,
    notes_dir: PathBuf,
    pool: SqlitePool,
    database: Database,
    vector_index: Arc<USearchVectorIndex>,
    hybrid_search: HybridSearchUseCase,
    suppression: WriteSuppressionRegistry,
    rescan_lock: RescanLock,
    app_handle: AppHandleCell,
    background: Arc<BackgroundTasks>,
    settings: Arc<FixedVaultSettings>,
    vault_writer: VaultWriterHandle,
}

impl VaultHarness {
    async fn new() -> Result<Self> {
        let temp_dir = tempfile::tempdir()?;
        let raw_vault_root = temp_dir.path().join("vault");
        let raw_notes_dir = raw_vault_root.join("notes");
        let library_root = temp_dir.path().join("library");
        let db_path = temp_dir.path().join("vault.db");
        let index_path = temp_dir.path().join("vectors").join("vault.usearch");
        std::fs::create_dir_all(&raw_notes_dir)?;
        std::fs::create_dir_all(&library_root)?;

        // Canonicalize so macOS /var -> /private/var matches across watcher, writer, and FileAccessConfig.
        let vault_root = std::fs::canonicalize(&raw_vault_root)?;
        let notes_dir = vault_root.join("notes");

        lattice_core::shared::testing::sqlite::write_migrated(&db_path).await?;
        let pool = SqlitePool::connect_with(lattice_core::shared::testing::sqlite::file_options(
            &db_path,
        ))
        .await?;
        let database = Database::new(pool.clone());

        let cas = Arc::new(ContentAddressedStorage::with_root(library_root));
        let file_storage = Arc::new(SecureFileStorage::new()) as Arc<dyn FileStoragePort>;
        let content_extractor = Arc::new(
            ContentExtractionAdapter::new()
                .with_extractor(ContentExtractor::new().with_workers(ExtractionWorkers::new())),
        ) as Arc<dyn ContentExtractionPort>;
        let embedder = Arc::new(HashedTextEmbedder::new(EMBEDDING_DIM, MODEL_IDENTITY));
        let doc_repo = Arc::new(DocumentRepositoryImpl::new(database.clone()));
        let chunk_repo =
            Arc::new(ChunkRepository::new(database.clone())) as Arc<dyn ChunkRepositoryPort>;
        let embedding_repo = Arc::new(EmbeddingRepository::new(database.clone()))
            as Arc<dyn EmbeddingRepositoryPort>;
        let vector_index = Arc::new(USearchVectorIndex::open_or_create(
            EMBEDDING_DIM,
            index_path,
        )?);
        let vector_port = Arc::clone(&vector_index) as Arc<dyn VectorSearchPort>;
        let text_search =
            Arc::new(SqliteTextSearch::new(database.clone())) as Arc<dyn TextSearchPort>;

        let sweep_gate = Arc::new(SweepGate::default());
        sweep_gate.open();
        let library_gc = Arc::new(
            LibraryGc::new(
                Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
                Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
                sweep_gate,
            )
            .with_intents(FileIntents::new(database.clone())),
        );

        let index_file = Arc::new(
            IndexFileUseCase::new(
                Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
                file_storage,
                content_extractor,
                Arc::clone(&embedder) as Arc<dyn EmbeddingPort>,
                Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
                embedding_repo,
                database.clone(),
            )
            .with_vector_search(Arc::clone(&vector_port))
            .with_library_gc(Arc::clone(&library_gc)),
        );
        let delete_document = Arc::new(DeleteDocumentUseCase::new(
            Arc::clone(&vector_port),
            database.clone(),
            Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
            library_gc,
            Arc::new(NonWebArchive),
        ));

        let hybrid_search = HybridSearchUseCase::new(
            Arc::clone(&embedder) as Arc<dyn EmbeddingPort>,
            vector_port,
            text_search,
        )
        .with_chunk_repository(chunk_repo);

        let mut settings_dto = SettingsDto::default();
        settings_dto.vault.enabled = true;
        settings_dto.vault.watch_external_changes = true;
        settings_dto.vault.vault_path = vault_root.to_string_lossy().into_owned();
        let settings = Arc::new(FixedVaultSettings(settings_dto));

        let suppression = WriteSuppressionRegistry::new();
        let rescan_lock = RescanLock::default();
        let app_handle: AppHandleCell = Arc::new(std::sync::RwLock::new(None));
        let background = Arc::new(BackgroundTasks::default());

        let vault_writer = start_vault_writer(
            Arc::clone(&settings),
            suppression.clone(),
            database.clone(),
            &background,
        );

        let note_index_sink = NoteIndexSinkAdapter::new(
            index_file as Arc<dyn FileIndexPipeline>,
            delete_document as Arc<dyn NoteRemovalPipeline>,
            doc_repo as Arc<dyn DocumentRepository>,
            Arc::new(SqliteVaultNoteDocumentRepo(database.clone())),
            Arc::new(ReadyEmbedding),
            Arc::new(FixedChunkSize(512)),
            Arc::new(FileAccessConfig::new(vec![vault_root.clone()])),
            Arc::new(IndexingState::new()),
        );
        vault_writer.set_note_index_sink(Arc::new(note_index_sink));

        Ok(Self {
            _temp_dir: temp_dir,
            vault_root,
            notes_dir,
            pool,
            database,
            vector_index,
            hybrid_search,
            suppression,
            rescan_lock,
            app_handle,
            background,
            settings,
            vault_writer,
        })
    }

    async fn rescan(&self) -> Result<RescanSummary> {
        Ok(rescan_vault(
            self.database.clone(),
            self.vault_root.clone(),
            self.suppression.clone(),
            &self.rescan_lock,
            Arc::clone(&self.app_handle),
            Arc::clone(&self.background),
            Some(&self.vault_writer),
        )
        .await?)
    }

    async fn wait_for_outbox_settled(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vault_write_outbox")
                .fetch_one(&self.pool)
                .await?;
            if pending == 0 {
                return Ok(());
            }
            let deferred: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM vault_write_outbox WHERE retry_at > unixepoch()",
            )
            .fetch_one(&self.pool)
            .await?;
            if deferred > 0 {
                let rows: Vec<(String, i64, i64)> = sqlx::query_as(
                    "SELECT note_id, mirror_complete, retry_at FROM vault_write_outbox",
                )
                .fetch_all(&self.pool)
                .await?;
                bail!("vault writer deferred outbox entries instead of indexing: {rows:?}");
            }
            if Instant::now() >= deadline {
                bail!("timed out waiting for {pending} vault_write_outbox entries to settle");
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn mapped_document_id(&self, note_id: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            "SELECT document_id FROM vault_note_documents WHERE note_id = ?",
        )
        .bind(note_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    async fn table_count(&self, table: &str) -> Result<i64> {
        let sql: &'static str = match table {
            "daily_notes_workspace" => "SELECT COUNT(*) FROM daily_notes_workspace",
            "vault_note_documents" => "SELECT COUNT(*) FROM vault_note_documents",
            "documents" => "SELECT COUNT(*) FROM documents",
            "text_chunks" => "SELECT COUNT(*) FROM text_chunks",
            "text_embeddings" => "SELECT COUNT(*) FROM text_embeddings",
            "chunks_fts" => "SELECT COUNT(*) FROM chunks_fts",
            "chunks_trigram" => "SELECT COUNT(*) FROM chunks_trigram",
            other => return Err(anyhow!("unsupported table_count target: {other}")),
        };
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }

    async fn shutdown(self) -> Result<()> {
        self.background.close();
        tokio::time::timeout(Duration::from_secs(5), self.background.wait()).await?;
        Ok(())
    }
}

#[tokio::test]
async fn vault_note_create_edit_and_delete_propagate_through_sync_to_hybrid_search() -> Result<()> {
    let harness = VaultHarness::new().await?;
    let now = Utc::now();
    // Backdate created_at by 120s so ghost-sweep creation grace (30s) is satisfied immediately.
    // Give anchor-note and mutable-note v2 a settled updated_at slightly ahead of file write time
    // so subsequent rescans do not spuriously re-import unchanged files, while mutable-note v1
    // sits 60s in the past so overwriting it on disk makes mtime strictly > SQL updated_at.
    let created_ts = (now - ChronoDuration::seconds(120)).to_rfc3339();
    let settled_updated_ts = (now + ChronoDuration::seconds(10)).to_rfc3339();
    let v1_updated_ts = (now - ChronoDuration::seconds(60)).to_rfc3339();

    // Anchor note stays in the vault so deleting `mutable-note` does not trigger the
    // empty-directory cloud-sync ghost-sweep safeguard.
    let anchor_path = harness.notes_dir.join("anchor-note.md");
    std::fs::write(
        &anchor_path,
        format_vault_note(
            "anchor-note",
            "Cartography Reference",
            &created_ts,
            &settled_updated_ts,
            &["maps", "reference"],
            "Mercator rhumb lines intersect meridians at constant azimuth angles. See [[Field Atlas]].",
        ),
    )?;

    let mutable_path = harness.notes_dir.join("mutable-note.md");
    std::fs::write(
        &mutable_path,
        format_vault_note(
            "mutable-note",
            "Seabird Telemetry",
            &created_ts,
            &v1_updated_ts,
            &["ornithology", "telemetry"],
            "Wandering albatross pelagic navigation exploits dynamic soaring over [[Southern Ocean Currents]].",
        ),
    )?;

    // 1. Create slice: rescan discovers both notes, vault_writer indexes them via NoteIndexSinkAdapter.
    let create_summary = harness.rescan().await?;
    assert_eq!(create_summary.imported, 2);
    assert_eq!(create_summary.deleted, 0);
    harness
        .wait_for_outbox_settled(Duration::from_secs(10))
        .await?;

    assert_eq!(harness.table_count("daily_notes_workspace").await?, 2);
    assert_eq!(harness.table_count("vault_note_documents").await?, 2);
    assert_eq!(harness.table_count("documents").await?, 2);

    let anchor_doc_id = harness
        .mapped_document_id("anchor-note")
        .await?
        .ok_or_else(|| anyhow!("anchor-note must be mapped to a document"))?;
    let mutable_doc_v1 = harness
        .mapped_document_id("mutable-note")
        .await?
        .ok_or_else(|| anyhow!("mutable-note must be mapped to a document"))?;

    let v1_search = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("albatross pelagic navigation", 5))
        .await?;
    let v1_top = v1_search
        .results
        .first()
        .ok_or_else(|| anyhow!("expected search hit for newly dropped vault note"))?;
    assert_eq!(v1_top.document_id.as_deref(), Some(mutable_doc_v1.as_str()));
    assert!(
        v1_top.content.contains("[[Southern Ocean Currents]]"),
        "indexed chunk should preserve Obsidian wikilinks from the note body"
    );

    // 2. Edit slice: replace Phrase A with Phrase B on disk -> rescan -> reindex supersedes v1.
    std::fs::write(
        &mutable_path,
        format_vault_note(
            "mutable-note",
            "Tidepool Ecology",
            &created_ts,
            &settled_updated_ts,
            &["marine", "ecology"],
            "Bioluminescent dinoflagellate tidepool blooms shimmer along rocky intertidal coves.",
        ),
    )?;

    let edit_summary = harness.rescan().await?;
    assert_eq!(edit_summary.imported, 1);
    assert_eq!(edit_summary.deleted, 0);
    harness
        .wait_for_outbox_settled(Duration::from_secs(10))
        .await?;

    // Superseded v1 document must be deleted so only 2 documents remain in the corpus.
    assert_eq!(harness.table_count("documents").await?, 2);
    assert_eq!(harness.table_count("vault_note_documents").await?, 2);

    let mutable_doc_v2 = harness
        .mapped_document_id("mutable-note")
        .await?
        .ok_or_else(|| anyhow!("mutable-note must remain mapped after edit"))?;
    assert_ne!(
        mutable_doc_v1, mutable_doc_v2,
        "edited note should replace the previous CAS-backed document row"
    );

    let phrase_b_hybrid = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "bioluminescent dinoflagellate tidepool",
            5,
        ))
        .await?;
    let top_b = phrase_b_hybrid
        .results
        .first()
        .ok_or_else(|| anyhow!("expected hybrid hit for updated phrase B"))?;
    assert_eq!(top_b.document_id.as_deref(), Some(mutable_doc_v2.as_str()));

    let phrase_a_hybrid = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("albatross pelagic navigation", 5))
        .await?;
    assert!(
        !phrase_a_hybrid.results.iter().any(|r| {
            r.document_id.as_deref() == Some(mutable_doc_v1.as_str())
                || r.content.to_ascii_lowercase().contains("albatross")
        }),
        "old phrase A (v1) must no longer appear in hybrid search after vault note edit: {:?}",
        phrase_a_hybrid.results
    );

    let phrase_a_bm25 = harness
        .hybrid_search
        .execute(SearchRequestDto {
            query: "albatross pelagic".to_owned(),
            limit: Some(5),
            threshold: None,
            mode: SearchModeDto::BM25,
        })
        .await?;
    assert!(
        phrase_a_bm25.results.is_empty(),
        "old phrase A must no longer match in BM25 after vault note edit"
    );

    let chunks_v2 = harness.table_count("text_chunks").await?;
    assert_eq!(harness.table_count("text_embeddings").await?, chunks_v2);
    assert_eq!(harness.table_count("chunks_fts").await?, chunks_v2);
    assert_eq!(harness.vector_index.count(), usize::try_from(chunks_v2)?);

    // 3. Delete slice: remove mutable-note.md from disk -> rescan ghost-sweep -> full removal.
    std::fs::remove_file(&mutable_path)?;

    let delete_summary = harness.rescan().await?;
    assert_eq!(delete_summary.deleted, 1);
    assert_eq!(delete_summary.imported, 0);
    harness
        .wait_for_outbox_settled(Duration::from_secs(10))
        .await?;

    assert_eq!(harness.table_count("daily_notes_workspace").await?, 1);
    assert_eq!(harness.table_count("vault_note_documents").await?, 1);
    assert_eq!(harness.table_count("documents").await?, 1);
    assert_eq!(harness.mapped_document_id("mutable-note").await?, None);

    let remaining_chunks = harness.table_count("text_chunks").await?;
    assert_eq!(
        harness.table_count("text_embeddings").await?,
        remaining_chunks
    );
    assert_eq!(harness.table_count("chunks_fts").await?, remaining_chunks);
    assert_eq!(
        harness.table_count("chunks_trigram").await?,
        remaining_chunks
    );
    assert_eq!(
        harness.vector_index.count(),
        usize::try_from(remaining_chunks)?
    );

    let deleted_search = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "bioluminescent dinoflagellate tidepool",
            5,
        ))
        .await?;
    assert!(
        !deleted_search.results.iter().any(|r| {
            r.document_id.as_deref() == Some(mutable_doc_v2.as_str())
                || r.document_id.as_deref() == Some(mutable_doc_v1.as_str())
                || r.content.to_ascii_lowercase().contains("dinoflagellate")
        }),
        "deleted vault note must disappear from hybrid search results: {:?}",
        deleted_search.results
    );

    let deleted_bm25 = harness
        .hybrid_search
        .execute(SearchRequestDto {
            query: "bioluminescent dinoflagellate tidepool".to_owned(),
            limit: Some(5),
            threshold: None,
            mode: SearchModeDto::BM25,
        })
        .await?;
    assert!(
        deleted_bm25.results.is_empty(),
        "deleted vault note must disappear from BM25 search results"
    );

    let anchor_search = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("Mercator rhumb azimuth", 5))
        .await?;
    assert_eq!(
        anchor_search
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(anchor_doc_id.as_str())
    );
    assert!(
        anchor_path.exists(),
        "surviving vault note must stay on disk"
    );

    harness.shutdown().await
}

#[tokio::test]
async fn vault_sync_ignores_hidden_unsupported_untracked_and_conflict_files() -> Result<()> {
    let harness = VaultHarness::new().await?;
    let now = Utc::now();
    let created_ts = (now - ChronoDuration::seconds(90)).to_rfc3339();
    let updated_ts = (now + ChronoDuration::seconds(10)).to_rfc3339();

    // One genuine tracked vault note.
    std::fs::write(
        harness.notes_dir.join("valid-note.md"),
        format_vault_note(
            "valid-note",
            "Seismology Log",
            &created_ts,
            &updated_ts,
            &["geology"],
            "Piezoelectric seismographs detect teleseismic shear waves across continental shields.",
        ),
    )?;

    // Files that must be ignored without corrupting the DB or search index.
    std::fs::write(harness.notes_dir.join(".DS_Store"), b"\x00\x01\x02binary")?;
    std::fs::write(
        harness.notes_dir.join(".hidden-scratch.md"),
        "# Hidden Note\n\nSecret hiddenxylo payload without Lattice frontmatter.\n",
    )?;
    std::fs::write(
        harness.notes_dir.join("notes-export.txt"),
        "Unsupported plain text export with unsupportedtxttoken inside notes folder.",
    )?;
    std::fs::write(
        harness.notes_dir.join("sketch.png"),
        b"\x89PNG\r\n\x1a\nnot-a-markdown-note",
    )?;
    std::fs::write(
        harness.notes_dir.join("untracked.md"),
        "# Scratchpad\n\nUntrackedplainmd without frontmatter envelope.\n",
    )?;
    std::fs::write(
        harness
            .notes_dir
            .join("valid-note.replaced-20260101-120000.md"),
        format_vault_note(
            "conflict-copy",
            "Replaced Copy",
            &created_ts,
            &updated_ts,
            &[],
            "Setasideconflictcopy must never be imported or indexed.",
        ),
    )?;
    let nested_dir = harness.notes_dir.join(".obsidian");
    std::fs::create_dir_all(&nested_dir)?;
    std::fs::write(
        nested_dir.join("nested-note.md"),
        format_vault_note(
            "nested-note",
            "Nested Note",
            &created_ts,
            &updated_ts,
            &[],
            "Nestedhiddendirnote must not be scanned from subfolders.",
        ),
    )?;

    let first = harness.rescan().await?;
    assert_eq!(first.imported, 1);
    assert_eq!(first.deleted, 0);
    harness
        .wait_for_outbox_settled(Duration::from_secs(10))
        .await?;

    // Second pass must be a no-op (idempotent).
    let second = harness.rescan().await?;
    assert_eq!(second.imported, 0);
    assert_eq!(second.deleted, 0);

    let note_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM daily_notes_workspace ORDER BY id")
            .fetch_all(&harness.pool)
            .await?;
    assert_eq!(note_ids, vec!["valid-note".to_owned()]);
    assert_eq!(harness.table_count("documents").await?, 1);
    assert_eq!(harness.table_count("vault_note_documents").await?, 1);

    for ignored_query in [
        "hiddenxylo",
        "unsupportedtxttoken",
        "Untrackedplainmd",
        "Setasideconflictcopy",
        "Nestedhiddendirnote",
    ] {
        let hit = harness
            .hybrid_search
            .execute(SearchRequestDto {
                query: ignored_query.to_owned(),
                limit: Some(5),
                threshold: None,
                mode: SearchModeDto::BM25,
            })
            .await?;
        assert!(
            hit.results.is_empty(),
            "ignored file token '{ignored_query}' must not enter the search index"
        );
    }

    let valid_doc_id = harness
        .mapped_document_id("valid-note")
        .await?
        .ok_or_else(|| anyhow!("valid-note must be mapped"))?;
    let valid_hit = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "piezoelectric seismographs teleseismic",
            5,
        ))
        .await?;
    assert_eq!(
        valid_hit
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(valid_doc_id.as_str())
    );

    harness.shutdown().await
}

#[tokio::test]
async fn vault_watcher_indexes_dropped_markdown_note_end_to_end() -> Result<()> {
    let harness = VaultHarness::new().await?;
    let watcher = VaultWatcherHandle::new(
        Arc::clone(&harness.settings),
        harness.database.clone(),
        harness.suppression.clone(),
        Arc::clone(&harness.background),
        harness.rescan_lock.clone(),
        harness.vault_writer.clone(),
    );
    // `reconfigure_and_wait().await` waits until the OS watch handle is registered.
    watcher.reconfigure_and_wait().await;

    let ts = (Utc::now() - ChronoDuration::seconds(30)).to_rfc3339();
    let watched_note = harness.notes_dir.join("live-watch-note.md");
    std::fs::write(
        &watched_note,
        format_vault_note(
            "live-watch-note",
            "Upper Atmosphere Notes",
            &ts,
            &ts,
            &["atmosphere"],
            "Stratospheric noctilucent mesosphere clouds crystallize around meteoric dust.",
        ),
    )?;

    // Wait for notify debounce (800ms) + import_one + vault_writer indexing via NoteIndexSinkAdapter.
    let deadline = Instant::now() + Duration::from_secs(10);
    let doc_id = loop {
        if let Some(id) = harness.mapped_document_id("live-watch-note").await? {
            let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vault_write_outbox")
                .fetch_one(&harness.pool)
                .await?;
            if pending == 0 {
                break id;
            }
        }
        if Instant::now() >= deadline {
            bail!("timed out waiting for VaultWatcherHandle to ingest live-watch-note.md");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    let response = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "stratospheric noctilucent mesosphere",
            5,
        ))
        .await?;
    let top = response
        .results
        .first()
        .ok_or_else(|| anyhow!("watcher-ingested note must be searchable"))?;
    assert_eq!(top.document_id.as_deref(), Some(doc_id.as_str()));
    assert!(top.content.contains("noctilucent"));

    harness.shutdown().await
}
