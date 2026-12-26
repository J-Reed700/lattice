//! Orthogonal subsystem structs partitioned out of [`super::ContainerInner`],
//! together with their synchronous composition helpers.
//!
//! Splitting the container's state into four cohesive groups keeps each layer's
//! ownership clear:
//! - [`FeatureModules`]: the seven DDD feature modules (exposed via `Deref` on `Container`).
//! - [`EngineModules`]: LLM/embedding runtimes, function calling, search cache, summary tier.
//! - [`WorkspaceServices`]: web, vault sync, settings side-effects, edits, review, corpus & passage indexes.
//! - [`RuntimeHandles`]: job runtime, sweep gate, allowed roots, in-flight run registries, and `AppHandle`.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::allowed_roots::AllowedRoots;
use super::super::modules::{
    AIModule, CoreModule, FileOpsModule, IndexingModule, LibraryModule, SearchModule, SystemModule,
};
use super::port_bindings::ActiveModelReadiness;
use super::swappable::{
    ContainerVaultNoteDocuments, SwappableEmbeddingStarter, SwappableHubSpokeTrigger,
};
use super::Container;
use crate::features::embedding::runtime::EmbeddingRuntime;
use crate::features::embedding::service::DynamicEmbedding as DynamicEmbeddingService;
use crate::features::function_calling::executor::{FunctionExecutor, FunctionExecutorServices};
use crate::features::function_calling::registry::register_custom_query_tools;
use crate::features::function_calling::{FunctionExecutorTrait, FunctionRegistryTrait};
use crate::features::llm::instances::LlmInstances;
use crate::features::llm::warmup::WarmupBoard;
use crate::features::web::services::web::{build_instance_client, public_web_client, WebService};
use lattice_core::application::contracts::settings::CustomToolSettingsDto;
use lattice_core::application::ports::EmbeddingPort as EmbeddingServiceTrait;
use lattice_core::application::ports::SettingsSideEffectsPort;
use lattice_core::shared::constants::WEB_REQUEST_TIMEOUT;
use lattice_core::shared::error::Result;

/// The seven DDD feature modules wired in independent stack frames at startup.
///
/// [`Container`] implements `Deref<Target = FeatureModules>` so callers access
/// `container.core`, `container.system`, `container.ai`, etc. directly.
#[derive(Clone)]
pub struct FeatureModules {
    /// Core infrastructure (DB, security, runtime, credentials)
    pub core: Arc<CoreModule>,

    /// System operations (settings, health, backup, cache, updates, metrics, stats)
    pub system: Arc<SystemModule>,

    /// File system operations (open, metadata, wikilinks, extraction)
    pub file_ops: Arc<FileOpsModule>,

    /// Document management (tags, favorites, recent, mentions)
    pub library: Arc<LibraryModule>,

    /// AI operations (LLM, conversations, Q&A, AI-powered tags)
    pub ai: Arc<AIModule>,

    /// Document ingestion (indexing, web scraping, batch imports)
    pub indexing: Arc<IndexingModule>,

    /// Search operations (semantic, hybrid, file, recency)
    pub search: Arc<SearchModule>,
}

/// Process-wide AI, embedding, function-calling, search-cache, and summary engines.
#[derive(Clone)]
pub(crate) struct EngineModules {
    /// Every LLM loaded now, for every role: chats, the Learning model, the
    /// router and the utility model.
    pub(crate) llm_instances: Arc<LlmInstances>,
    /// What every model load shares: the per-backend schedulers, the
    /// artifacts known not to start, and the sidecar's device probe.
    pub(crate) llm_runtime: crate::features::llm::loading::LlmRuntime,
    /// Each model role's latest warm-up, read by windows that open after it began.
    pub(crate) warmups: Arc<WarmupBoard>,
    /// Owns embedding readiness checks, loading, and retry cooldown.
    pub(crate) embedding_runtime: Arc<EmbeddingRuntime>,
    /// Starts the llama-server the embedding model runs on.
    pub(crate) embedding_starter:
        Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    /// Shared swappable cell backing `embedding_starter` so
    /// `Container::with_embedding_starter` updates every module that captured it.
    pub(super) swappable_embedding_starter: Arc<SwappableEmbeddingStarter>,
    /// The embedding servers `embedding_starter` has started, for the
    /// activity view.
    pub(crate) embedding_servers: Arc<crate::features::embedding::activity::StartedServers>,
    /// Function calling registry for LLM tools
    pub(crate) function_registry: Arc<dyn FunctionRegistryTrait>,
    /// Function executor for LLM tools
    pub(crate) function_executor: Arc<dyn FunctionExecutorTrait>,
    /// The one search result cache: the search commands read it and every
    /// indexer invalidates it, so all of them must reach the same instance.
    pub(crate) query_cache: Arc<crate::features::search::query_cache::QueryCache>,
    /// The summary tier's trigger and open indexes. Indexing reports to the
    /// trigger; registration installs and clears its hook.
    pub(crate) summary_tier: Arc<crate::features::summaries::di::SummaryTier>,
}

/// Workspace-scoped domain & infrastructure services shared across features.
#[derive(Clone)]
pub(crate) struct WorkspaceServices {
    /// The one web service, held as itself rather than as its trait so the
    /// reader command can ask for a page and be told when the text was
    /// actually read — something the model's tool output has no field for.
    pub(crate) web_service: Arc<WebService>,
    /// Frozen copies of cited web pages; its captures run on `jobs`.
    pub(crate) web_page_snapshots: Arc<crate::features::web::snapshots::WebPageSnapshotService>,
    /// Pictures shown inline in chat answers; fetched through `web_service`.
    pub(crate) chat_images: Arc<crate::features::web::images::ChatImageService>,
    /// All vault writes flow through a single mpsc-fed worker; see
    /// `features::vault::writeback`.
    pub(crate) vault_writer: crate::features::vault::writeback::VaultWriterHandle,
    /// Dynamically reconfigurable filesystem watcher for external vault edits.
    pub(crate) vault_watcher: crate::features::vault::watcher::VaultWatcherHandle,
    /// Watched folders monitor driving incremental indexing.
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
    /// Shared content-edit pipeline for `edits` commands.
    pub(crate) content_edits: Arc<lattice_core::shared::edits::ContentEdits>,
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
}

/// Process-wide runtime coordinators, task/run registries, security roots, and Tauri handle.
#[derive(Clone)]
pub(crate) struct RuntimeHandles {
    /// Durable background jobs. Features register a handler per kind during
    /// plugin setup; shutdown closes and drains it before the database closes.
    pub(crate) jobs: Arc<lattice_core::shared::runtime::jobs::JobRuntime>,
    /// Whether the sweeps that delete files no row names may run. Shut until
    /// startup finds that this database owns the files; the snapshot and
    /// picture services hold the same gate.
    pub(crate) sweep_gate: Arc<lattice_core::shared::fs::SweepGate>,
    /// Swappable trigger notifying the Memory Hub spoke uplink / memory-forward
    /// jobs without adding a `features::conversation -> features::hub` edge.
    pub(super) hub_spoke_trigger: Arc<SwappableHubSpokeTrigger>,
    /// The readable-folder policy; same `Arc` as the one in
    /// `ContainerSettingsSideEffects`.
    pub(crate) allowed_roots: Arc<AllowedRoots>,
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
    /// Tauri AppHandle, populated at app boot when `Container::new` receives
    /// `Some(app_handle)`. The sidecar runtime handles the LLM factory needs
    /// are read from it, so that the bundled `llama-server` child process is
    /// registered with the shutdown sweep. `None` only in test fixtures
    /// (`MockAppContainer` covers most test paths); LLM-load-time
    /// `InvalidConfig` errors fire if a real path tries to use the
    /// LLM with no handle attached.
    pub(crate) app_handle: Option<tauri::AppHandle>,
}

/// Engine primitives and server starters built before the seven feature modules.
pub(super) struct EngineBootstrap {
    pub(super) embedding_runtime: Arc<EmbeddingRuntime>,
    pub(super) llm_instances: Arc<LlmInstances>,
    pub(super) query_cache: Arc<crate::features::search::query_cache::QueryCache>,
    pub(super) summary_tier: Arc<crate::features::summaries::di::SummaryTier>,
    pub(super) extraction_workers: crate::features::indexing::engine::extraction::ExtractionWorkers,
    pub(super) backend_devices: Arc<crate::features::llm::engine::system::BackendDevices>,
    pub(super) llm_runtime: crate::features::llm::loading::LlmRuntime,
    pub(super) embedding_servers: Arc<crate::features::embedding::activity::StartedServers>,
    pub(super) rerank_starter:
        Arc<dyn crate::features::search::engine::llama_reranker::RerankServerStarter>,
    pub(super) swappable_embedding_starter: Arc<SwappableEmbeddingStarter>,
    pub(super) embedding_starter:
        Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    pub(super) health_embedding: Arc<dyn EmbeddingServiceTrait>,
}

pub(super) fn build_engine_bootstrap(app_handle: Option<&tauri::AppHandle>) -> EngineBootstrap {
    let embedding_runtime = Arc::new(EmbeddingRuntime::new());
    // The embedding and reranking servers are the servers outside the pool
    // of LLMs that their admission may stop while they are idle.
    let current_embedding = Arc::new(super::super::modules::current_server::CurrentServer::new(
        "embedding server",
    ));
    let current_reranker = Arc::new(super::super::modules::current_server::CurrentServer::new(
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
    let llm_runtime = crate::features::llm::loading::LlmRuntime::new(Arc::clone(&backend_devices));
    // Needs the app before the search module opens: its backfill starts
    // the embedding server.
    let embedding_servers =
        Arc::new(crate::features::embedding::activity::StartedServers::default());
    let rerank_starter: Arc<
        dyn crate::features::search::engine::llama_reranker::RerankServerStarter,
    > = Arc::new(super::super::modules::reranking::SidecarRerankStarter::new(
        app_handle.cloned(),
        llm_instances.clone(),
        llm_runtime.clone(),
        current_reranker,
    ));
    let initial_embedding_starter: Arc<
        dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter,
    > = Arc::new(crate::features::embedding::activity::WatchedStarter::new(
        Arc::new(
            super::super::modules::embedding::SidecarEmbeddingStarter::new(
                app_handle.cloned(),
                llm_instances.clone(),
                llm_runtime.clone(),
                current_embedding,
            ),
        ),
        Arc::clone(&embedding_servers),
    ));
    let swappable_embedding_starter =
        Arc::new(SwappableEmbeddingStarter::new(initial_embedding_starter));
    let embedding_starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter> =
        Arc::clone(&swappable_embedding_starter)
            as Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>;

    let health_embedding = Arc::new(DynamicEmbeddingService::new(embedding_runtime.clone()))
        as Arc<dyn EmbeddingServiceTrait>;

    EngineBootstrap {
        embedding_runtime,
        llm_instances,
        query_cache,
        summary_tier,
        extraction_workers,
        backend_devices,
        llm_runtime,
        embedding_servers,
        rerank_starter,
        swappable_embedding_starter,
        embedding_starter,
        health_embedding,
    }
}

pub(super) fn build_runtime_handles(
    jobs: Arc<lattice_core::shared::runtime::jobs::JobRuntime>,
    sweep_gate: Arc<lattice_core::shared::fs::SweepGate>,
    allowed_roots: Arc<AllowedRoots>,
    app_handle: Option<tauri::AppHandle>,
) -> RuntimeHandles {
    RuntimeHandles {
        jobs,
        sweep_gate,
        hub_spoke_trigger: Arc::new(SwappableHubSpokeTrigger::default()),
        allowed_roots,
        turn_cancellation: Arc::new(
            crate::features::conversation::chat::cancellation::TurnCancellationRegistry::new(),
        ),
        research_waiters: Arc::new(crate::features::conversation::chat::ResearchWaiters::new()),
        outline_run_registry: Arc::new(
            crate::features::learning::outline_progress::OutlineRunRegistry::new(),
        ),
        draft_run_registry: Arc::new(
            crate::features::learning::outline_draft::DraftRunRegistry::new(),
        ),
        practical_run_registry: Arc::new(
            crate::features::learning::practical_runs::PracticalRunRegistry::new(),
        ),
        app_handle,
    }
}

/// Vault writer, watcher, suppression registry, rescan lock, and watched-folder monitor.
pub(super) struct VaultSyncHandles {
    pub(super) vault_writer: crate::features::vault::writeback::VaultWriterHandle,
    pub(super) vault_watcher: crate::features::vault::watcher::VaultWatcherHandle,
    pub(super) watched_folders: Arc<crate::features::indexing::watched_folders::WatchedFolders>,
    pub(super) vault_write_suppression: crate::features::vault::watcher::WriteSuppressionRegistry,
    pub(super) vault_rescan_lock: crate::features::vault::watcher::RescanLock,
}

pub(super) fn build_function_executor(
    modules: &FeatureModules,
    embedding_runtime: &Arc<EmbeddingRuntime>,
    function_registry: &Arc<dyn FunctionRegistryTrait>,
    web_service: &Arc<WebService>,
    configured_custom_tools: Vec<CustomToolSettingsDto>,
) -> Result<Arc<dyn FunctionExecutorTrait>> {
    if let Err(e) =
        register_custom_query_tools(function_registry.as_ref(), &configured_custom_tools)
    {
        tracing::warn!(
            "Failed to register one or more custom tools during startup: {}",
            e
        );
    }
    let custom_tool_map: HashMap<String, CustomToolSettingsDto> = configured_custom_tools
        .into_iter()
        .filter(|tool| tool.enabled)
        .map(|tool| (tool.name.clone(), tool))
        .collect();

    let embedding_service = Arc::new(DynamicEmbeddingService::new(embedding_runtime.clone()))
        as Arc<dyn EmbeddingServiceTrait>;

    Ok(Arc::new(FunctionExecutor::new_with_custom_tools(
        FunctionExecutorServices {
            registry: function_registry.clone(),
            embedding_service,
            search_service: modules.search.search_service().clone(),
            bm25_service: modules.search.bm25_search_service().clone(),
            hybrid_search: modules.search.hybrid_search_use_case().clone(),
            document_repository: modules.search.document_repo().clone(),
            chunk_repository: modules.indexing.chunk_repository().clone(),
            tag_service: modules.library.tag_service().clone(),
            favorites_repository: modules.library.favorites_repo().clone(),
            recent_documents_repository: modules.library.recent_docs_repo().clone(),
            file_storage: modules.indexing.file_storage().clone(),
            web_service: web_service.clone(),
            http_client: public_web_client()?,
            custom_tool_client: build_instance_client(WEB_REQUEST_TIMEOUT)?,
        },
        custom_tool_map,
    )) as Arc<dyn FunctionExecutorTrait>)
}

pub(super) fn build_vault_sync(modules: &FeatureModules) -> VaultSyncHandles {
    let vault_write_suppression = crate::features::vault::watcher::WriteSuppressionRegistry::new();
    let vault_rescan_lock = crate::features::vault::watcher::RescanLock::default();
    let vault_writer = crate::features::vault::writeback::start_vault_writer(
        Arc::clone(modules.system.get_settings_use_case()),
        vault_write_suppression.clone(),
        modules.core.database().clone(),
        modules.core.background(),
    );
    let vault_watcher = crate::features::vault::watcher::VaultWatcherHandle::new(
        Arc::clone(modules.system.get_settings_use_case()),
        modules.core.database().clone(),
        vault_write_suppression.clone(),
        Arc::clone(modules.core.background()),
        vault_rescan_lock.clone(),
        vault_writer.clone(),
    );

    let mut watched_left_out = modules.core.app_owned_roots().to_vec();
    if let Ok(snapshots) = lattice_core::shared::fs::roots::web_snapshots_root() {
        watched_left_out.push(snapshots);
    }
    watched_left_out.push(lattice_core::shared::fs::roots::log_root());
    let watched_file_repo =
        crate::infrastructure::persistence::repositories::watched_files::WatchedFileRepository::new(
            modules.core.database().clone(),
        );
    let watched_folders = Arc::new(
        crate::features::indexing::watched_folders::WatchedFolders::new(
            Arc::clone(modules.system.get_settings_use_case()) as _,
            Arc::clone(modules.indexing.index_runs()),
            watched_file_repo,
            Arc::clone(modules.core.background()),
            watched_left_out,
        ),
    );

    VaultSyncHandles {
        vault_writer,
        vault_watcher,
        watched_folders,
        vault_write_suppression,
        vault_rescan_lock,
    }
}

pub(super) fn build_passage_indexes(
    core: &Arc<CoreModule>,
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

/// Corpus service plus optional Explorer folder and course passage indexes.
pub(super) struct CorpusAndIndexes {
    pub(super) corpus: Arc<crate::features::corpus::service::CompositeCorpusService>,
    pub(super) folder_index:
        Option<Arc<crate::features::explorer::index::manager::FolderIndexManager>>,
    pub(super) course_indexes:
        Option<Arc<crate::features::learning::references::course_index::CourseIndexes>>,
    pub(super) index_turns: Option<Arc<crate::infrastructure::passage_index::EmbedTurns>>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn attach_app_handle_and_build_corpus(
    modules: &FeatureModules,
    jobs: &Arc<lattice_core::shared::runtime::jobs::JobRuntime>,
    vault: &VaultSyncHandles,
    allowed_roots: &Arc<AllowedRoots>,
    web_snapshot_events: &Arc<crate::features::web::snapshots::AppEvents>,
    web_service: &Arc<WebService>,
    web_page_snapshots: &Arc<crate::features::web::snapshots::WebPageSnapshotService>,
    app_handle: Option<&tauri::AppHandle>,
) -> CorpusAndIndexes {
    if let Some(handle) = app_handle {
        vault.vault_writer.set_app_handle(handle.clone());
        vault.vault_watcher.set_app_handle(handle.clone());
        allowed_roots.set_app_handle(handle.clone());
        crate::features::web::snapshots::attach_tauri_events(web_snapshot_events, handle.clone());
        // A page that refuses the HTTP client is read in a hidden window of
        // the app's own browser engine, which exists only from here on.
        let browser: Arc<dyn crate::features::web::traits::BrowserPageReader> = Arc::new(
            crate::features::web::services::browser_reader::BrowserReader::new(handle.clone()),
        );
        web_service.attach_browser(Arc::clone(&browser));
        web_page_snapshots.attach_browser(browser);

        let events = handle.clone();
        jobs.observe(move |job| {
            use tauri::Emitter;
            if let Err(error) = events.emit(lattice_core::shared::runtime::jobs::STATUS_EVENT, job)
            {
                tracing::debug!(%error, "Could not publish a job status to the window");
            }
        });

        let embedders: Arc<dyn crate::infrastructure::passage_index::EmbedderSource> = Arc::new(
            crate::features::embedding::di::AppEmbedders::new(handle.clone()),
        );
        let (folder_index, course_indexes, turns) =
            build_passage_indexes(&modules.core, jobs, embedders);
        let corpus = super::super::modules::corpus::corpus_service(
            &modules.core,
            &modules.file_ops,
            Arc::clone(modules.indexing.web_archive())
                as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
            Some(Arc::clone(&folder_index)),
        );
        CorpusAndIndexes {
            corpus,
            folder_index: Some(folder_index),
            course_indexes: Some(course_indexes),
            index_turns: Some(turns),
        }
    } else {
        let corpus = super::super::modules::corpus::corpus_service(
            &modules.core,
            &modules.file_ops,
            Arc::clone(modules.indexing.web_archive())
                as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
            None,
        );
        CorpusAndIndexes {
            corpus,
            folder_index: None,
            course_indexes: None,
            index_turns: None,
        }
    }
}

/// Install the post-construction vault note-index sink and start filesystem watchers.
///
/// The vault writer starts before the container exists, so its corpus sink is
/// installed here once the indexing pipeline is built. Until then — and in
/// tests that pass `None` — the writer defers its outbox entries and retries
/// on the next pass. The sink gets only the pieces it uses, never the
/// container: the container owns the writer, so a container handle inside the
/// sink would be a reference cycle that keeps the writer's lifetime guard from
/// ever dropping.
pub(super) fn install_vault_index_hooks(container: &Container) {
    use crate::features::indexing::note_index_sink::NoteIndexSinkAdapter;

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
        .services()
        .vault_writer
        .set_note_index_sink(Arc::new(note_index_sink));
    container.services().vault_watcher.trigger_reconfigure();
    container
        .services()
        .watched_folders
        .start(Arc::new(ActiveModelReadiness(container.active_embedding())));
}
