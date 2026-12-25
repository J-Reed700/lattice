//! DDD-Aligned Dependency Injection Container
//!
//! `Container` is the composition root. `Container::new` builds the seven
//! feature modules in `interfaces::di::modules` plus the runtime state that
//! outlives them: the chat/router/utility model caches, the embedding
//! runtime, the vault writer, and the Tauri `AppHandle`.
//!
//! Feature accessors do **not** live here. Each feature registers its own
//! surface on `Container` from an `impl Container` block in
//! `features::<feature>::di`, so a feature's wiring and the getters that
//! expose it sit in one file. Rust allows inherent impls anywhere in the
//! crate, so `State<'_, Container>` call sites in commands and plugins see
//! exactly the same API either way.
//!
//! What stays in this module: the struct, its construction, and the
//! cross-cutting core accessors (DB pool/connection, security context,
//! file-access config, and the data-dir-derived paths).

use crate::features::embedding::runtime::EmbeddingRuntime;
use crate::features::embedding::service::DynamicEmbedding as DynamicEmbeddingService;
use crate::features::function_calling::executor::{FunctionExecutor, FunctionExecutorServices};
use crate::features::function_calling::registry::{
    init_function_registry, register_custom_query_tools,
};
use crate::features::function_calling::{FunctionExecutorTrait, FunctionRegistryTrait};
use crate::features::llm::instances::LlmInstances;
use crate::features::llm::warmup::WarmupBoard;
use crate::features::web::services::web::{build_instance_client, public_web_client, WebService};
use crate::interfaces::settings_side_effects::ContainerSettingsSideEffects;
use lattice_core::application::ports::EmbeddingPort as EmbeddingServiceTrait;
use lattice_core::application::ports::SettingsSideEffectsPort;
use lattice_core::shared::constants::WEB_REQUEST_TIMEOUT;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

mod accessors;
mod activity;
mod port_bindings;

/// Composition root for the application's dependency graph.
///
/// Holds seven feature modules (see `interfaces::di::modules`) instead of one
/// field per service: each module constructor gets and releases its own stack
/// frame, which is what keeps boot inside the 2MB thread stack.
///
/// All fields live behind a single `Arc<ContainerInner>`, so `Container::clone()`
/// is a single atomic refcount increment rather than cloning 44 fields.
///
/// Commands can use either:
/// - `State<'_, Container>` (the common case; feature registrars supply the
///   getters, see the module docs above)
/// - `State<'_, SearchModule>` for direct module access
#[derive(Clone)]
pub struct Container {
    inner: Arc<ContainerInner>,
}

impl std::ops::Deref for Container {
    type Target = ContainerInner;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// Inner state of [`Container`], shared across all clones via `Arc`.
#[derive(Clone)]
pub struct ContainerInner {
    /// Core infrastructure (DB, security, runtime, credentials)
    pub core: Arc<super::modules::CoreModule>,

    /// System operations (settings, health, backup, cache, updates, metrics, stats)
    pub system: Arc<super::modules::SystemModule>,

    /// File system operations (open, metadata, wikilinks, extraction)
    pub file_ops: Arc<super::modules::FileOpsModule>,

    /// Document management (tags, favorites, recent, mentions)
    pub library: Arc<super::modules::LibraryModule>,

    /// AI operations (LLM, conversations, Q&A, AI-powered tags)
    pub ai: Arc<super::modules::AIModule>,

    /// Document ingestion (indexing, web scraping, batch imports)
    pub indexing: Arc<super::modules::IndexingModule>,

    /// Search operations (semantic, hybrid, file, recency)
    pub search: Arc<super::modules::SearchModule>,

    /// Function calling registry for LLM tools
    pub(crate) function_registry: Arc<dyn FunctionRegistryTrait>,

    /// Function executor for LLM tools
    pub(crate) function_executor: Arc<dyn FunctionExecutorTrait>,

    /// The one web service, held as itself rather than as its trait so the
    /// reader command can ask for a page and be told when the text was
    /// actually read — something the model's tool output has no field for.
    pub(crate) web_service: Arc<WebService>,

    /// Every LLM loaded now, for every role: chats, the Learning model, the
    /// router and the utility model.
    pub(crate) llm_instances: Arc<LlmInstances>,
    /// Each model role's latest warm-up, read by windows that open after it began.
    pub(crate) warmups: Arc<WarmupBoard>,
    /// Owns embedding readiness checks, loading, and retry cooldown.
    pub(crate) embedding_runtime: Arc<EmbeddingRuntime>,
    /// Starts the llama-server the embedding model runs on.
    pub(crate) embedding_starter:
        Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    /// Shared swappable cell backing `embedding_starter` so
    /// `Container::with_embedding_starter` updates every module that captured it.
    swappable_embedding_starter: Arc<SwappableEmbeddingStarter>,
    /// Swappable trigger notifying the Memory Hub spoke uplink / memory-forward
    /// jobs without adding a `features::conversation -> features::hub` edge.
    hub_spoke_trigger: Arc<SwappableHubSpokeTrigger>,
    /// The embedding servers `embedding_starter` has started, for the
    /// activity view.
    pub(crate) embedding_servers: Arc<crate::features::embedding::activity::StartedServers>,

    /// All vault writes flow through a single mpsc-fed worker; see
    /// `features::vault::writeback`.
    pub(crate) vault_writer: crate::features::vault::writeback::VaultWriterHandle,

    /// Dynamically reconfigurable filesystem watcher for external vault edits.
    pub(crate) vault_watcher: crate::features::vault::watcher::VaultWatcherHandle,
    pub(crate) watched_folders: Arc<crate::features::indexing::watched_folders::WatchedFolders>,

    /// Shared by writer + watcher for loop suppression.
    pub(crate) vault_write_suppression: crate::features::vault::watcher::WriteSuppressionRegistry,

    /// Shared by the watcher and the rescan command, so full rescans never overlap.
    pub(crate) vault_rescan_lock: crate::features::vault::watcher::RescanLock,

    /// Settings side-effects port (audit P0-3 fix). Built post-AI-module
    /// so it has access to the loaded LLM instances and the function
    /// executor. Injected into freshly-constructed
    /// `UpdateSettingsUseCase` / `ResetSettingsUseCase` instances on
    /// every `Container::*_settings_use_case()` call so internal
    /// callers (tests, watch-folder helpers, future migration scripts)
    /// invalidate stale models just like the Tauri command path.
    pub(crate) settings_side_effects: Arc<dyn SettingsSideEffectsPort>,

    /// Durable background jobs. Features register a handler per kind during
    /// plugin setup; shutdown closes and drains it before the database closes.
    pub(crate) jobs: Arc<lattice_core::shared::runtime::jobs::JobRuntime>,

    /// Shared content-edit pipeline for `edits` commands.
    pub(crate) content_edits: Arc<lattice_core::shared::edits::ContentEdits>,

    /// Frozen copies of cited web pages; its captures run on `jobs`.
    pub(crate) web_page_snapshots: Arc<crate::features::web::snapshots::WebPageSnapshotService>,

    /// Pictures shown inline in chat answers; fetched through `web_service`.
    pub(crate) chat_images: Arc<crate::features::web::images::ChatImageService>,

    /// Whether the sweeps that delete files no row names may run. Shut until
    /// startup finds that this database owns the files; the snapshot and
    /// picture services hold the same gate.
    pub(crate) sweep_gate: Arc<lattice_core::shared::fs::SweepGate>,

    /// Review: the opened repositories, rounds and filters behind the
    /// `git_review_*` commands. Built from the git adapters the composition
    /// root alone constructs.
    pub(crate) git_review: Arc<crate::features::git_review::service::GitReviewService>,

    /// Unified corpus source service aggregating Library and (when attached)
    /// Explorer corpus providers behind `lattice-core` ports.
    pub(crate) corpus: Arc<crate::features::corpus::service::CompositeCorpusService>,

    /// The Explorer's folder indexes: the open folder and its builds, which
    /// run as jobs. Built with the app handle, which it loads the embedder
    /// through; `None` in test fixtures.
    pub(crate) folder_index:
        Option<Arc<crate::features::explorer::index::manager::FolderIndexManager>>,

    /// Every course's evidence index and its builds, which run as jobs.
    /// Built with the app handle beside `folder_index`, sharing its embedder
    /// source and search factory; `None` in test fixtures.
    pub(crate) course_indexes:
        Option<Arc<crate::features::learning::references::course_index::CourseIndexes>>,

    /// The turn order the folder and course indexes embed in. Built with
    /// them; `None` in test fixtures.
    pub(crate) index_turns: Option<Arc<crate::infrastructure::passage_index::EmbedTurns>>,

    /// The one registry of in-flight turn stop buttons for this process: a
    /// stop press and the turn it targets must meet in the same map.
    pub(crate) turn_cancellation:
        Arc<crate::features::conversation::chat::cancellation::TurnCancellationRegistry>,

    /// The one map of commands waiting on their deep research turns for this
    /// process: a research job and the command it answers must meet in it.
    pub(crate) research_waiters: Arc<crate::features::conversation::chat::ResearchWaiters>,

    /// The one registry of in-flight learning outline runs for this process.
    pub(crate) outline_run_registry:
        Arc<crate::features::learning::outline_progress::OutlineRunRegistry>,

    /// The one registry of learning outline drafts being reviewed, repaired
    /// or accepted in this process.
    pub(crate) draft_run_registry: Arc<crate::features::learning::outline_draft::DraftRunRegistry>,

    /// The one registry of executing learning practical runs for this process.
    pub(crate) practical_run_registry:
        Arc<crate::features::learning::practical_runs::PracticalRunRegistry>,

    /// The one search result cache: the search commands read it and every
    /// indexer invalidates it, so all of them must reach the same instance.
    pub(crate) query_cache: Arc<crate::features::search::query_cache::QueryCache>,

    /// The summary tier's trigger and open indexes. Indexing reports to the
    /// trigger; registration installs and clears its hook.
    pub(crate) summary_tier: Arc<crate::features::summaries::di::SummaryTier>,

    /// What every model load shares: the per-backend schedulers, the
    /// artifacts known not to start, and the sidecar's device probe.
    pub(crate) llm_runtime: crate::features::llm::loading::LlmRuntime,

    /// Tauri AppHandle, populated at app boot when `Container::new` receives
    /// `Some(app_handle)`. The sidecar runtime handles the LLM factory needs
    /// are read from it, so that the bundled `llama-server` child process is
    /// registered with the shutdown sweep. `None` only in test fixtures
    /// (MockAppContainer covers most test paths); LLM-load-time
    /// `InvalidConfig` errors fire if a real path tries to use the
    /// LLM with no handle attached.
    ///
    /// This field is the audit P1-2 ("Container god-object") tradeoff
    /// made deliberately: the sidecar architecture genuinely
    /// requires those handles to reach the LLM factory, and threading
    /// them through every call would add a parameter to dozens of
    /// methods. The long-term cleanup is to split Container into a
    /// wiring layer + a runtime-state layer (audit P1-2).
    pub(crate) app_handle: Option<tauri::AppHandle>,

    /// The readable-folder policy; same `Arc` as the one in
    /// `ContainerSettingsSideEffects`.
    pub(crate) allowed_roots: Arc<super::allowed_roots::AllowedRoots>,
}

impl Container {
    /// Builds the DI container by initializing each feature module in turn.
    ///
    /// Initializing modules separately keeps each constructor's stack frame
    /// bounded instead of placing the entire graph on a single frame.
    pub async fn new(
        database: Database,
        app_handle: Option<tauri::AppHandle>,
        data_dir: PathBuf,
        background: Arc<lattice_core::shared::runtime::background::BackgroundTasks>,
    ) -> Result<Self> {
        // These are populated asynchronously when models load
        let embedding_runtime = Arc::new(EmbeddingRuntime::new());
        // The embedding and reranking servers are the servers outside the pool
        // of LLMs that their admission may stop while they are idle.
        let current_embedding = Arc::new(super::modules::current_server::CurrentServer::new(
            "embedding server",
        ));
        let current_reranker = Arc::new(super::modules::current_server::CurrentServer::new(
            "reranking server",
        ));
        let llm_instances = Arc::new(
            LlmInstances::new()
                .with_evictable(current_embedding.clone())
                .with_evictable(current_reranker.clone()),
        );
        tracing::info!("Building DI container modules");

        // State more than one feature reaches. Each is built once, here, and
        // handed to whatever uses it, so every user shares the one instance.
        let query_cache = Arc::new(crate::features::search::query_cache::QueryCache::for_search());
        let summary_tier = Arc::new(crate::features::summaries::di::SummaryTier::new());
        let extraction_workers =
            crate::features::indexing::engine::extraction::ExtractionWorkers::new();
        let backend_devices = Arc::new(crate::features::llm::engine::system::BackendDevices::new());
        let llm_runtime =
            crate::features::llm::loading::LlmRuntime::new(Arc::clone(&backend_devices));
        // Needs the app before the search module opens: its backfill starts
        // the embedding server.
        let embedding_servers =
            Arc::new(crate::features::embedding::activity::StartedServers::default());
        let rerank_starter: Arc<
            dyn crate::features::search::engine::llama_reranker::RerankServerStarter,
        > = Arc::new(super::modules::reranking::SidecarRerankStarter::new(
            app_handle.clone(),
            llm_instances.clone(),
            llm_runtime.clone(),
            current_reranker,
        ));
        let initial_embedding_starter: Arc<
            dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter,
        > = Arc::new(crate::features::embedding::activity::WatchedStarter::new(
            Arc::new(super::modules::embedding::SidecarEmbeddingStarter::new(
                app_handle.clone(),
                llm_instances.clone(),
                llm_runtime.clone(),
                current_embedding,
            )),
            Arc::clone(&embedding_servers),
        ));
        let swappable_embedding_starter =
            Arc::new(SwappableEmbeddingStarter::new(initial_embedding_starter));
        let embedding_starter: Arc<
            dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter,
        > = Arc::clone(&swappable_embedding_starter)
            as Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>;

        let health_embedding = Arc::new(DynamicEmbeddingService::new(embedding_runtime.clone()))
            as Arc<dyn EmbeddingServiceTrait>;

        // CoreModule builds shared singletons (security, runtime, credentials)
        // Stack frame for this construction is freed before Layer 2 begins
        let core = Arc::new(
            super::modules::CoreModule::new(database.clone(), data_dir.clone(), background).await?,
        );

        tracing::debug!("CoreModule initialized");

        let git_review = super::modules::review::git_review_service(
            core.database().clone(),
            Arc::clone(core.credentials()),
            core.data_dir(),
            extraction_workers.clone(),
        );

        // Each module builds its own dependencies. Stack frames are independent.

        let system = Arc::new(
            super::modules::SystemModule::new(
                database.clone(),
                core.clone(),
                Arc::clone(&backend_devices),
                health_embedding,
            )
            .await?,
        );
        tracing::debug!("SystemModule initialized");

        let search = Arc::new(
            super::modules::SearchModule::new(
                database.clone(),
                core.clone(),
                system.settings_repo().as_ref(),
                embedding_runtime.clone(),
                embedding_starter.clone(),
                rerank_starter,
            )
            .await?,
        );
        tracing::debug!("SearchModule initialized");

        let tag_service = crate::features::tags::di::build_service(database.clone());
        let library = Arc::new(
            super::modules::LibraryModule::new(database.clone(), core.clone(), tag_service.clone())
                .await?,
        );
        tracing::debug!("LibraryModule initialized");

        let web_archive = crate::features::web::di::build_archive()?;
        let file_ops = Arc::new(
            super::modules::FileOpsModule::new(
                database.clone(),
                core.clone(),
                extraction_workers.clone(),
                tag_service.clone(),
                web_archive.clone(),
            )
            .await?,
        );
        tracing::debug!("FileOpsModule initialized");

        let ai = Arc::new(
            super::modules::AIModule::new(
                database.clone(),
                core.clone(),
                llm_instances.clone(),
                backend_devices,
                tag_service,
            )
            .await?,
        );
        tracing::debug!("AIModule initialized");

        let sweep_gate = Arc::new(lattice_core::shared::fs::SweepGate::default());
        let indexing = Arc::new(
            super::modules::IndexingModule::new(
                database,
                core.clone(),
                embedding_runtime.clone(),
                search.vector_search().clone(),
                web_archive,
                crate::features::indexing::di::IndexingShared {
                    query_cache: query_cache.clone(),
                    index_observer: summary_tier.trigger().clone(),
                    extraction_workers,
                    sweep_gate: Arc::clone(&sweep_gate),
                },
            )
            .await?,
        );
        tracing::debug!("IndexingModule initialized");

        tracing::info!("Container fully initialized with 7 modules");

        let function_registry = Arc::new(init_function_registry()?);
        let configured_custom_tools = match system.get_settings_use_case().execute().await {
            Ok(settings) => settings.llm.custom_tools,
            Err(e) => {
                tracing::warn!(
                    "Failed to load settings for custom tool registration; continuing with built-in tools only: {}",
                    e
                );
                Vec::new()
            }
        };

        if let Err(e) =
            register_custom_query_tools(function_registry.as_ref(), &configured_custom_tools)
        {
            tracing::warn!(
                "Failed to register one or more custom tools during startup: {}",
                e
            );
        }
        let custom_tool_map: HashMap<
            String,
            lattice_core::application::contracts::settings::CustomToolSettingsDto,
        > = configured_custom_tools
            .into_iter()
            .filter(|tool| tool.enabled)
            .map(|tool| (tool.name.clone(), tool))
            .collect();

        let embedding_service = Arc::new(DynamicEmbeddingService::new(embedding_runtime.clone()))
            as Arc<dyn EmbeddingServiceTrait>;
        // One service for the whole process: its page cache and its per-site
        // request queue are only worth anything if every caller shares them.
        let web_service = Arc::new(WebService::new(core.data_dir())?);
        web_service.attach_pdf_extractor(Arc::new(ContentPdfExtractor));

        let function_executor = Arc::new(FunctionExecutor::new_with_custom_tools(
            FunctionExecutorServices {
                registry: function_registry.clone(),
                embedding_service,
                search_service: search.search_service().clone(),
                bm25_service: search.bm25_search_service().clone(),
                hybrid_search: search.hybrid_search_use_case().clone(),
                document_repository: search.document_repo().clone(),
                chunk_repository: indexing.chunk_repository().clone(),
                tag_service: library.tag_service().clone(),
                favorites_repository: library.favorites_repo().clone(),
                recent_documents_repository: library.recent_docs_repo().clone(),
                file_storage: indexing.file_storage().clone(),
                web_service: web_service.clone(),
                http_client: public_web_client()?,
                custom_tool_client: build_instance_client(WEB_REQUEST_TIMEOUT)?,
            },
            custom_tool_map,
        )) as Arc<dyn FunctionExecutorTrait>;

        let vault_write_suppression =
            crate::features::vault::watcher::WriteSuppressionRegistry::new();
        let vault_rescan_lock = crate::features::vault::watcher::RescanLock::default();
        let vault_writer = crate::features::vault::writeback::start_vault_writer(
            Arc::clone(system.get_settings_use_case()),
            vault_write_suppression.clone(),
            core.database().clone(),
            core.background(),
        );
        let vault_watcher = crate::features::vault::watcher::VaultWatcherHandle::new(
            Arc::clone(system.get_settings_use_case()),
            core.database().clone(),
            vault_write_suppression.clone(),
            Arc::clone(core.background()),
            vault_rescan_lock.clone(),
            vault_writer.clone(),
        );

        let mut watched_left_out = core.app_owned_roots().to_vec();
        if let Ok(snapshots) = lattice_core::shared::fs::roots::web_snapshots_root() {
            watched_left_out.push(snapshots);
        }
        watched_left_out.push(lattice_core::shared::fs::roots::log_root());
        let watched_folders = Arc::new(
            crate::features::indexing::watched_folders::WatchedFolders::new(
                Arc::clone(system.get_settings_use_case()) as _,
                Arc::clone(indexing.index_runs()),
                crate::infrastructure::persistence::repositories::watched_files::WatchedFileRepository::new(
                    core.database().clone(),
                ),
                Arc::clone(core.background()),
                watched_left_out,
            ),
        );

        let allowed_roots = Arc::new(super::allowed_roots::AllowedRoots::new(
            system.settings_repo().clone(),
            core.database().clone(),
            core.app_owned_roots().to_vec(),
            Arc::clone(core.file_access_config()),
        ));

        let settings_side_effects: Arc<dyn SettingsSideEffectsPort> =
            Arc::new(ContainerSettingsSideEffects {
                allowed_roots: Arc::clone(&allowed_roots),
                llm_instances: llm_instances.clone(),
                function_executor: function_executor.clone(),
                settings_repository: system.settings_repo().clone(),
                database: core.database().clone(),
                vault_writer: vault_writer.clone(),
                vault_watcher: vault_watcher.clone(),
                watched_folders: Arc::clone(&watched_folders),
                web_service: Arc::clone(&web_service),
                credentials: Arc::clone(core.credentials()),
            });

        let jobs = lattice_core::shared::runtime::jobs::JobRuntime::new(core.database().clone());
        let content_edits = lattice_learning::edits::content_edits(core.database())?;
        let web_snapshot_events = Arc::new(crate::features::web::snapshots::AppEvents::default());
        let web_page_snapshots = crate::features::web::di::build_page_snapshots(
            core.database().clone(),
            Arc::clone(&jobs),
            Arc::clone(&web_snapshot_events),
            Arc::clone(core.background()),
            Arc::clone(&sweep_gate),
        )?;
        let chat_images = crate::features::web::di::build_chat_images(
            core.database().clone(),
            Arc::clone(&web_service),
            Arc::clone(core.background()),
            Arc::clone(&sweep_gate),
        )?;

        let turn_cancellation = Arc::new(
            crate::features::conversation::chat::cancellation::TurnCancellationRegistry::new(),
        );
        let research_waiters =
            Arc::new(crate::features::conversation::chat::ResearchWaiters::new());
        let outline_run_registry =
            Arc::new(crate::features::learning::outline_progress::OutlineRunRegistry::new());
        let draft_run_registry =
            Arc::new(crate::features::learning::outline_draft::DraftRunRegistry::new());
        let practical_run_registry =
            Arc::new(crate::features::learning::practical_runs::PracticalRunRegistry::new());
        let (corpus, folder_index, course_indexes, index_turns) = if let Some(handle) =
            app_handle.as_ref()
        {
            vault_writer.set_app_handle(handle.clone());
            vault_watcher.set_app_handle(handle.clone());
            allowed_roots.set_app_handle(handle.clone());
            web_snapshot_events.attach(handle.clone());
            // A page that refuses the HTTP client is read in a hidden window of
            // the app's own browser engine, which exists only from here on.
            let browser = Arc::new(
                crate::features::web::services::browser_reader::BrowserReader::new(handle.clone()),
            );
            web_service.attach_browser(Arc::clone(&browser));
            web_page_snapshots.attach_browser(browser);

            let events = handle.clone();
            jobs.observe(move |job| {
                use tauri::Emitter;
                if let Err(error) =
                    events.emit(lattice_core::shared::runtime::jobs::STATUS_EVENT, job)
                {
                    tracing::debug!(%error, "Could not publish a job status to the window");
                }
            });

            let embedders: Arc<dyn crate::infrastructure::passage_index::EmbedderSource> = Arc::new(
                crate::features::embedding::di::AppEmbedders::new(handle.clone()),
            );
            let (folder_index, course_indexes, turns) =
                build_passage_indexes(&core, &jobs, embedders);
            let corpus = super::modules::corpus::corpus_service(
                &core,
                &file_ops,
                Arc::clone(indexing.web_archive())
                    as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
                Some(Arc::clone(&folder_index)),
            );
            (
                corpus,
                Some(folder_index),
                Some(course_indexes),
                Some(turns),
            )
        } else {
            let corpus = super::modules::corpus::corpus_service(
                &core,
                &file_ops,
                Arc::clone(indexing.web_archive())
                    as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
                None,
            );
            (corpus, None, None, None)
        };

        let has_app_handle = app_handle.is_some();
        let container = Self {
            inner: Arc::new(ContainerInner {
                core,
                system,
                file_ops,
                library,
                ai,
                indexing,
                search,
                function_registry,
                function_executor,
                web_service,
                llm_instances,
                warmups: Arc::new(WarmupBoard::default()),
                embedding_runtime,
                embedding_starter,
                swappable_embedding_starter,
                hub_spoke_trigger: Arc::new(SwappableHubSpokeTrigger::default()),
                embedding_servers,
                vault_writer,
                vault_watcher,
                watched_folders,
                vault_write_suppression,
                vault_rescan_lock,
                settings_side_effects,
                jobs,
                content_edits,
                web_page_snapshots,
                chat_images,
                sweep_gate,
                turn_cancellation,
                research_waiters,
                outline_run_registry,
                draft_run_registry,
                practical_run_registry,
                query_cache,
                summary_tier,
                llm_runtime,
                git_review,
                corpus,
                folder_index,
                course_indexes,
                index_turns,
                app_handle,
                allowed_roots,
            }),
        };

        if has_app_handle {
            // The vault writer starts before the container exists, so its corpus
            // sink is installed here, once the indexing pipeline is built. Until
            // then — and in tests that pass `None` — the writer defers its
            // outbox entries and retries on the next pass. The sink gets only the
            // pieces it uses, never the container: the container owns the writer,
            // so a container handle inside the sink would be a reference cycle
            // that keeps the writer's lifetime guard from ever dropping.
            use crate::features::indexing::note_index_sink::NoteIndexSinkAdapter;
            use port_bindings::ActiveModelReadiness;
            let note_index_sink = NoteIndexSinkAdapter::new(
                container.index_file_use_case(),
                container.delete_document_use_case(),
                Arc::clone(container.indexing.document_repo()),
                Arc::new(ContainerVaultNoteDocuments(
                    container.core.database().clone(),
                )),
                Arc::new(ActiveModelReadiness(container.active_embedding())),
                container.get_settings_use_case(),
                container.file_access_config(),
                Arc::clone(container.indexing.indexing_state()),
            )
            .with_index_runs(Arc::clone(container.indexing.index_runs()));
            container
                .vault_writer
                .set_note_index_sink(Arc::new(note_index_sink));
            container.vault_watcher.trigger_reconfigure();
            container
                .watched_folders
                .start(Arc::new(ActiveModelReadiness(container.active_embedding())));
        }

        Ok(container)
    }

    /// Serve embeddings through `starter` instead of the bundled sidecar.
    /// Tools that build a container without the app (the shipped-path eval)
    /// pass a [`StandaloneServers`](super::modules::standalone::StandaloneServers).
    /// Replaces the shared inner starter cell so every module (including
    /// `SearchModule`) uses `starter` from here on.
    pub fn with_embedding_starter(
        self,
        starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    ) -> Self {
        self.swappable_embedding_starter.replace(Arc::new(
            crate::features::embedding::activity::WatchedStarter::new(
                starter,
                Arc::clone(&self.embedding_servers),
            ),
        ));
        self
    }

    /// Serve the reranker in `gguf` through `starter` instead of the bundled
    /// sidecar, as the evals that build a container without the app do.
    pub async fn with_reranker(
        self,
        gguf: impl Into<PathBuf>,
        starter: Arc<dyn crate::features::search::engine::llama_reranker::RerankServerStarter>,
    ) -> Self {
        self.search.reranker().serve_from(gguf, starter).await;
        self
    }

    /// The folder and course indexes, embedding through `embedders`. The app
    /// wires them during [`Container::new`] when given an `AppHandle`; an eval
    /// with no app passes its own here.
    pub fn with_passage_indexes(
        mut self,
        embedders: Arc<dyn crate::infrastructure::passage_index::EmbedderSource>,
    ) -> Self {
        let inner = Arc::make_mut(&mut self.inner);
        let (folder_index, course_indexes, turns) =
            build_passage_indexes(&inner.core, &inner.jobs, embedders);
        inner.corpus = super::modules::corpus::corpus_service(
            &inner.core,
            &inner.file_ops,
            Arc::clone(inner.indexing.web_archive())
                as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
            Some(Arc::clone(&folder_index)),
        );
        inner.folder_index = Some(folder_index);
        inner.course_indexes = Some(course_indexes);
        inner.index_turns = Some(turns);
        self
    }
}

fn build_passage_indexes(
    core: &Arc<super::modules::CoreModule>,
    jobs: &Arc<lattice_core::shared::runtime::jobs::JobRuntime>,
    embedders: Arc<dyn crate::infrastructure::passage_index::EmbedderSource>,
) -> (
    Arc<crate::features::explorer::index::manager::FolderIndexManager>,
    Arc<crate::features::learning::references::course_index::CourseIndexes>,
    Arc<crate::infrastructure::passage_index::EmbedTurns>,
) {
    let searches: Arc<dyn lattice_core::application::ports::hybrid_search::HybridSearchFactory> =
        Arc::new(crate::features::search::trait_def::HybridSearchUseCaseFactory);
    // One turn order for every index's embedding, so a course someone
    // waits on goes ahead of folder builds as well as other courses'.
    let turns: Arc<crate::infrastructure::passage_index::EmbedTurns> = Arc::default();
    let folder_index = crate::features::explorer::index::manager::FolderIndexManager::new(
        crate::features::explorer::index::manager::ManagerConfig::for_data_dir(core.data_dir()),
        Arc::clone(&embedders),
        Arc::clone(&searches),
        Arc::clone(jobs),
        Arc::clone(core.background()),
        Arc::clone(&turns),
    );
    let course_indexes = crate::features::learning::references::course_index::CourseIndexes::new(
        core.data_dir().join("course-index"),
        core.database().clone(),
        embedders,
        searches,
        Arc::clone(jobs),
        Arc::clone(core.background()),
        Arc::clone(&turns),
    );
    (folder_index, course_indexes, turns)
}

struct SwappableHubSpokeTrigger {
    inner: std::sync::RwLock<Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>>,
}

impl Default for SwappableHubSpokeTrigger {
    fn default() -> Self {
        Self {
            inner: std::sync::RwLock::new(Arc::new(
                lattice_core::application::ports::NoopHubSpokeTrigger,
            )),
        }
    }
}

impl SwappableHubSpokeTrigger {
    fn current(&self) -> Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort> {
        match self.inner.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    fn replace(&self, trigger: Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>) {
        match self.inner.write() {
            Ok(mut guard) => *guard = trigger,
            Err(poisoned) => *poisoned.into_inner() = trigger,
        }
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::HubSpokeTriggerPort for SwappableHubSpokeTrigger {
    async fn on_documents_assigned_to_space(&self, space_id: &str, document_ids: &[String]) {
        self.current()
            .on_documents_assigned_to_space(space_id, document_ids)
            .await;
    }

    async fn on_memory_committed(&self, memory_item_id: &str) {
        self.current().on_memory_committed(memory_item_id).await;
    }

    async fn on_memory_items_committed(&self, memory_item_ids: &[String]) {
        self.current()
            .on_memory_items_committed(memory_item_ids)
            .await;
    }

    async fn on_memory_revised(
        &self,
        target_memory_id: &str,
        kind: lattice_core::application::ports::MemoryRevisionForwardKind,
        replacement_memory_id: Option<&str>,
        replacement_text: Option<&str>,
    ) {
        self.current()
            .on_memory_revised(
                target_memory_id,
                kind,
                replacement_memory_id,
                replacement_text,
            )
            .await;
    }
}

struct SwappableEmbeddingStarter {
    inner:
        std::sync::RwLock<Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>>,
}

impl SwappableEmbeddingStarter {
    fn new(
        starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    ) -> Self {
        Self {
            inner: std::sync::RwLock::new(starter),
        }
    }

    fn current(&self) -> Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter> {
        match self.inner.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    fn replace(
        &self,
        starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    ) {
        match self.inner.write() {
            Ok(mut guard) => *guard = starter,
            Err(poisoned) => *poisoned.into_inner() = starter,
        }
    }
}

#[async_trait::async_trait]
impl crate::features::embedding::llama_cpp::EmbeddingServerStarter for SwappableEmbeddingStarter {
    async fn header(
        &self,
        gguf: &std::path::Path,
    ) -> Option<crate::features::embedding::llama_cpp::EmbeddingHeader> {
        let starter = self.current();
        starter.header(gguf).await
    }

    async fn accelerated(&self) -> bool {
        let starter = self.current();
        starter.accelerated().await
    }

    async fn start(
        &self,
        launch: &crate::features::embedding::llama_cpp::EmbeddingLaunch,
    ) -> Result<Arc<crate::infrastructure::llama_server::RunningLlamaServer>> {
        let starter = self.current();
        starter.start(launch).await
    }
}

struct ContainerVaultNoteDocuments(Database);

#[async_trait::async_trait]
impl crate::features::indexing::note_index_sink::VaultNoteDocumentRepo
    for ContainerVaultNoteDocuments
{
    async fn find_document_id(&self, note_id: &str) -> Result<Option<String>> {
        crate::features::vault::repository::find_note_document_id(&self.0, note_id).await
    }

    async fn upsert_document_id(&self, note_id: &str, document_id: &str) -> Result<()> {
        crate::features::vault::repository::upsert_note_document_id(&self.0, note_id, document_id)
            .await
    }

    async fn delete_mapping(&self, note_id: &str) -> Result<()> {
        crate::features::vault::repository::delete_note_document_mapping(&self.0, note_id).await
    }
}

/// Adapts the library's PDF extractor to `lattice_web::traits::PdfTextExtractor`
/// so web page reads share the same PDF extractor without coupling `lattice-web`
/// to `indexing`.
struct ContentPdfExtractor;

#[async_trait::async_trait]
impl crate::features::web::traits::PdfTextExtractor for ContentPdfExtractor {
    async fn extract_pdf_text(&self, body: Vec<u8>) -> Result<String> {
        let file = tokio::task::spawn_blocking(move || -> std::io::Result<tempfile::TempPath> {
            let mut file = tempfile::Builder::new().suffix(".pdf").tempfile()?;
            std::io::Write::write_all(&mut file, &body)?;
            Ok(file.into_temp_path())
        })
        .await
        .map_err(|error| {
            lattice_core::shared::error::AppError::Other(format!(
                "Could not hold the PDF to read it: {error}"
            ))
        })?
        .map_err(|error| {
            lattice_core::shared::error::AppError::Other(format!(
                "Could not hold the PDF to read it: {error}"
            ))
        })?;
        let extracted = crate::features::indexing::engine::extraction::ContentExtractor::new()
            .extract_from_file(&file)
            .await
            .map_err(|error| {
                lattice_core::shared::error::AppError::Other(format!(
                    "Could not read the PDF's text: {error}"
                ))
            })?;
        Ok(extracted.text.trim().to_string())
    }
}
