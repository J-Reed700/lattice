//! DDD-Aligned Dependency Injection Container
//!
//! `Container` is the composition root. `Container::new` wires the seven
//! feature modules in `interfaces::di::modules` together with three orthogonal
//! subsystem groups defined in [`subsystems`]:
//! - [`FeatureModules`] (exposed via `Deref` on `Container`)
//! - [`EngineModules`] (LLM, embedding, tool calling, query cache, summaries)
//! - [`WorkspaceServices`] (web, vault sync, settings side-effects, review, corpus, passage indexes)
//! - [`RuntimeHandles`] (jobs, sweep gate, allowed roots, in-flight run registries, `AppHandle`)
//!
//! Feature accessors do **not** live here. Each feature registers its own
//! surface on `Container` from an `impl Container` block in
//! `features::<feature>::di`, so a feature's wiring and the getters that
//! expose it sit in one file. Rust allows inherent impls anywhere in the
//! crate, so `State<'_, Container>` call sites in commands and plugins see
//! exactly the same API either way.
//!
//! What stays in this module: the root structs, composition, and top-level
//! harness overrides (`with_embedding_starter`, `with_reranker`,
//! `with_passage_indexes`). Cross-cutting accessors live in `accessors.rs`.

use std::path::PathBuf;
use std::sync::Arc;

use crate::features::function_calling::registry::init_function_registry;
use crate::features::function_calling::FunctionRegistryTrait;
use crate::features::llm::warmup::WarmupBoard;
use crate::interfaces::settings_side_effects::ContainerSettingsSideEffects;
use lattice_core::application::ports::SettingsSideEffectsPort;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;

mod accessors;
mod activity;
mod port_bindings;
mod subsystems;
mod swappable;

pub use subsystems::FeatureModules;
pub(crate) use subsystems::{EngineModules, RuntimeHandles, WorkspaceServices};

/// Composition root for the application's dependency graph.
///
/// Holds seven feature modules (see `interfaces::di::modules`) instead of one
/// field per service: each module constructor gets and releases its own stack
/// frame, which is what keeps boot inside the 2MB thread stack.
///
/// All state lives behind a single `Arc<ContainerInner>`, partitioned into four
/// cohesive subsystem structs, so `Container::clone()` is a single atomic
/// refcount increment.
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
    type Target = FeatureModules;

    fn deref(&self) -> &Self::Target {
        &self.inner.modules
    }
}

/// Inner state of [`Container`], shared across all clones via `Arc`.
#[derive(Clone)]
pub struct ContainerInner {
    /// Seven DDD feature modules built in independent stack frames.
    pub modules: FeatureModules,
    /// AI, embedding, tool-calling, search-cache, and summary engines.
    pub(crate) engines: EngineModules,
    /// Workspace web, vault, review, corpus, and passage-index services.
    pub(crate) services: WorkspaceServices,
    /// Process-wide jobs, gates, run registries, allowed roots, and `AppHandle`.
    pub(crate) runtime: RuntimeHandles,
}

impl Container {
    /// AI, embedding, function-calling, search-cache, and summary engines.
    pub(crate) fn engines(&self) -> &EngineModules {
        &self.inner.engines
    }

    /// Workspace-scoped web, vault, settings side-effects, review, corpus, and index services.
    pub(crate) fn services(&self) -> &WorkspaceServices {
        &self.inner.services
    }

    /// Process-wide jobs, run registries, sweep gate, allowed roots, and `AppHandle`.
    pub(crate) fn runtime(&self) -> &RuntimeHandles {
        &self.inner.runtime
    }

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
        let boot = subsystems::build_engine_bootstrap(app_handle.as_ref());

        // CoreModule builds shared singletons (security, runtime, credentials).
        // Stack frame for this construction is freed before Layer 2 begins.
        let core = Arc::new(
            super::modules::CoreModule::new(database.clone(), data_dir.clone(), background).await?,
        );
        tracing::debug!("CoreModule initialized");

        let git_review = super::modules::review::git_review_service(
            core.database().clone(),
            Arc::clone(core.credentials()),
            core.data_dir(),
            boot.extraction_workers.clone(),
        );

        // Each module builds its own dependencies. Stack frames are independent.
        let system = Arc::new(
            super::modules::SystemModule::new(
                database.clone(),
                core.clone(),
                Arc::clone(&boot.backend_devices),
                boot.health_embedding,
            )
            .await?,
        );
        tracing::debug!("SystemModule initialized");

        let search = Arc::new(
            super::modules::SearchModule::new(
                database.clone(),
                core.clone(),
                system.settings_repo().as_ref(),
                boot.embedding_runtime.clone(),
                boot.embedding_starter.clone(),
                boot.rerank_starter,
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
                boot.extraction_workers.clone(),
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
                boot.llm_instances.clone(),
                boot.backend_devices,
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
                boot.embedding_runtime.clone(),
                search.vector_search().clone(),
                web_archive,
                crate::features::indexing::di::IndexingShared {
                    query_cache: boot.query_cache.clone(),
                    index_observer: boot.summary_tier.trigger().clone(),
                    extraction_workers: boot.extraction_workers,
                    sweep_gate: Arc::clone(&sweep_gate),
                },
            )
            .await?,
        );
        tracing::debug!("IndexingModule initialized");
        tracing::info!("Container fully initialized with 7 modules");

        let modules = FeatureModules {
            core,
            system,
            file_ops,
            library,
            ai,
            indexing,
            search,
        };

        let function_registry: Arc<dyn FunctionRegistryTrait> = Arc::new(init_function_registry()?);
        let configured_custom_tools = match modules.system.get_settings_use_case().execute().await {
            Ok(settings) => settings.llm.custom_tools,
            Err(e) => {
                tracing::warn!(
                    "Failed to load settings for custom tool registration; continuing with built-in tools only: {}",
                    e
                );
                Vec::new()
            }
        };

        // One service for the whole process: its page cache and its per-site
        // request queue are only worth anything if every caller shares them.
        let web_service = Arc::new(crate::features::web::di::build_web_service(
            modules.core.data_dir(),
        )?);
        let function_executor = subsystems::build_function_executor(
            &modules,
            &boot.embedding_runtime,
            &function_registry,
            &web_service,
            configured_custom_tools,
        )?;

        let vault = subsystems::build_vault_sync(&modules);
        let allowed_roots = Arc::new(super::allowed_roots::AllowedRoots::new(
            modules.system.settings_repo().clone(),
            modules.core.database().clone(),
            modules.core.data_dir().to_path_buf(),
            modules.core.app_owned_roots().to_vec(),
            Arc::clone(modules.core.file_access_config()),
        ));
        let settings_side_effects: Arc<dyn SettingsSideEffectsPort> =
            Arc::new(ContainerSettingsSideEffects {
                allowed_roots: Arc::clone(&allowed_roots),
                llm_instances: boot.llm_instances.clone(),
                function_executor: function_executor.clone(),
                settings_repository: modules.system.settings_repo().clone(),
                database: modules.core.database().clone(),
                vault_writer: vault.vault_writer.clone(),
                vault_watcher: vault.vault_watcher.clone(),
                watched_folders: Arc::clone(&vault.watched_folders),
                web_service: Arc::clone(&web_service),
                credentials: Arc::clone(modules.core.credentials()),
            });

        let jobs =
            lattice_core::shared::runtime::jobs::JobRuntime::new(modules.core.database().clone());
        let content_edits = lattice_learning::edits::content_edits(modules.core.database())?;
        let web_snapshot_events = Arc::new(crate::features::web::snapshots::AppEvents::default());
        let web_page_snapshots = crate::features::web::di::build_page_snapshots(
            modules.core.database().clone(),
            Arc::clone(&jobs),
            Arc::clone(&web_snapshot_events),
            Arc::clone(modules.core.background()),
            Arc::clone(&sweep_gate),
        )?;
        let chat_images = crate::features::web::di::build_chat_images(
            modules.core.database().clone(),
            Arc::clone(&web_service),
            Arc::clone(modules.core.background()),
            Arc::clone(&sweep_gate),
        )?;

        let corpus_and_indexes = subsystems::attach_app_handle_and_build_corpus(
            &modules,
            &jobs,
            &vault,
            &allowed_roots,
            &web_snapshot_events,
            &web_service,
            &web_page_snapshots,
            app_handle.as_ref(),
        );

        let engines = EngineModules {
            llm_instances: boot.llm_instances,
            llm_runtime: boot.llm_runtime,
            warmups: Arc::new(WarmupBoard::default()),
            embedding_runtime: boot.embedding_runtime,
            embedding_starter: boot.embedding_starter,
            swappable_embedding_starter: boot.swappable_embedding_starter,
            embedding_servers: boot.embedding_servers,
            function_registry,
            function_executor,
            query_cache: boot.query_cache,
            summary_tier: boot.summary_tier,
        };
        let services = WorkspaceServices {
            web_service,
            web_page_snapshots,
            chat_images,
            vault_writer: vault.vault_writer,
            vault_watcher: vault.vault_watcher,
            watched_folders: vault.watched_folders,
            vault_write_suppression: vault.vault_write_suppression,
            vault_rescan_lock: vault.vault_rescan_lock,
            settings_side_effects,
            content_edits,
            git_review,
            corpus: corpus_and_indexes.corpus,
            folder_index: corpus_and_indexes.folder_index,
            course_indexes: corpus_and_indexes.course_indexes,
            index_turns: corpus_and_indexes.index_turns,
        };
        let runtime =
            subsystems::build_runtime_handles(jobs, sweep_gate, allowed_roots, app_handle);

        let has_app_handle = runtime.app_handle.is_some();
        let container = Self {
            inner: Arc::new(ContainerInner {
                modules,
                engines,
                services,
                runtime,
            }),
        };

        if has_app_handle {
            subsystems::install_vault_index_hooks(&container);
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
        self.engines().swappable_embedding_starter.replace(Arc::new(
            crate::features::embedding::activity::WatchedStarter::new(
                starter,
                Arc::clone(&self.engines().embedding_servers),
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
            subsystems::build_passage_indexes(&inner.modules.core, &inner.runtime.jobs, embedders);
        inner.services.corpus = super::modules::corpus::corpus_service(
            &inner.modules.core,
            &inner.modules.file_ops,
            Arc::clone(inner.modules.indexing.web_archive())
                as Arc<dyn lattice_core::domain::ports::article_archive::ArticleArchive>,
            Some(Arc::clone(&folder_index)),
        );
        inner.services.folder_index = Some(folder_index);
        inner.services.course_indexes = Some(course_indexes);
        inner.services.index_turns = Some(turns);
        self
    }
}
