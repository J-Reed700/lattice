//! The `SettingsSideEffectsPort` the Container wires: invalidating the
//! loaded LLMs a change makes stale, the custom-tool refresh, the vault's
//! backfill and pre-flight, and re-registering the source finders. It reaches into several features, so it is
//! composed here rather than inside settings.

use std::path::PathBuf;
use std::sync::Arc;

use crate::features::embedding::runtime::EmbeddingRuntime;
use crate::features::function_calling::FunctionExecutorTrait;
use crate::features::llm::instances::LlmInstances;
use crate::features::search::engine::vector_search::runtime_index::RuntimeVectorIndex;
use crate::features::search::query_cache::QueryCache;
use crate::features::summaries::di::SummaryTier;
use crate::features::vault::watcher::VaultWatcherHandle;
use crate::features::vault::writeback::VaultWriterHandle;
use crate::features::web::services::web::WebService;
use crate::interfaces::di::allowed_roots::AllowedRoots;
use lattice_core::application::ports::llm_port::InvalidationCause;
use lattice_core::application::ports::{
    CredentialsPort, LoadedEmbeddingModelPort, SettingsRepositoryPort, SettingsSideEffectsPort,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;
use parking_lot::RwLock;

/// Container-bound implementation of `SettingsSideEffectsPort`, so a
/// settings update, reset or import through any code path (Tauri command,
/// internal helper, test) invalidates the loaded LLMs it makes stale and
/// refreshes the custom-tool runtime configuration, and recomputes the
/// folders file-read IPC may reach when the vault or indexed folders change.
///
/// Each field is the same `Arc` that lives on Container, so this impl
/// observes the same state the rest of Container does.
pub(crate) struct ContainerSettingsSideEffects {
    /// The loaded LLMs. Same `Arc` as `Container::llm_instances`.
    pub(crate) llm_instances: Arc<LlmInstances>,

    /// Function executor for refreshing custom-tool runtime config.
    pub(crate) function_executor: Arc<dyn FunctionExecutorTrait>,

    /// Settings repository for re-reading custom_tools after a write.
    pub(crate) settings_repository: Arc<dyn SettingsRepositoryPort>,

    /// Used by the vault backfill side effect.
    pub(crate) database: Database,

    /// Backfill submits through this so it shares the FIFO queue with
    /// per-note writes.
    pub(crate) vault_writer: VaultWriterHandle,

    /// Reconfigures external file watching when vault settings change.
    pub(crate) vault_watcher: VaultWatcherHandle,

    /// Re-registers its finders when the sourcing settings change. Same
    /// `Arc` as `Container::web_service`.
    pub(crate) web_service: Arc<WebService>,

    /// The keyring the keyed finders' keys are read from.
    pub(crate) credentials: Arc<dyn CredentialsPort>,

    /// The readable folders. Same `Arc` as `Container::allowed_roots`.
    pub(crate) allowed_roots: Arc<AllowedRoots>,

    /// Live vector index for hot-rebinding compression settings with zero restart.
    pub(crate) runtime_index: Arc<RuntimeVectorIndex>,

    /// Live embedding runtime for reading the currently loaded embedding model.
    pub(crate) embedding_runtime: Arc<EmbeddingRuntime>,

    /// Live search query cache to evict when vector storage changes.
    pub(crate) query_cache: Arc<QueryCache>,

    /// Document summary tier for live toggle of `summary_index_enabled`.
    pub(crate) summary_tier: Arc<SummaryTier>,

    /// App data directory for summary index paths.
    pub(crate) data_dir: PathBuf,

    /// Shared background task group for summary and persistence workers.
    pub(crate) background: Arc<BackgroundTasks>,

    /// Optional Tauri AppHandle attached post-boot via `Container::with_app_handle`.
    pub(crate) app_handle: Arc<RwLock<Option<tauri::AppHandle>>>,
}

#[async_trait::async_trait]
impl SettingsSideEffectsPort for ContainerSettingsSideEffects {
    async fn check_vault_enable(&self, vault_path: &str) -> Result<()> {
        crate::features::vault::preflight::check_vault_root(vault_path).await
    }

    async fn on_settings_updated(
        &self,
        category: Option<lattice_core::application::contracts::settings::SettingsCategory>,
        hints: lattice_core::application::ports::settings_side_effects_port::SettingsTransitionHints,
    ) {
        use lattice_core::application::contracts::settings::SettingsCategory;

        // Submit through the writer queue so backfill shares the FIFO
        // with per-note writes and can't race fresh edits.
        if hints.vault_just_enabled {
            match self.settings_repository.get_all().await {
                Ok(settings) => {
                    if let Some(vault_root) = crate::features::vault::writeback::resolve_vault_root(
                        &settings.vault.vault_path,
                    ) {
                        tracing::info!(
                            vault_root = %vault_root.display(),
                            "Vault enabled — enqueueing one-shot backfill"
                        );
                        if let Err(error) = self.vault_writer.enqueue_backfill(&self.database).await
                        {
                            tracing::warn!(%error, "Could not persist vault backfill intent");
                        }
                    } else {
                        tracing::warn!(
                            "Vault enabled but vault root could not be resolved — skipping backfill"
                        );
                    }
                }
                Err(e) => tracing::warn!(
                    error = %e,
                    "Vault enabled but settings re-read failed — skipping backfill"
                ),
            }
        }

        if matches!(
            category,
            Some(SettingsCategory::Indexing) | Some(SettingsCategory::Vault) | None
        ) {
            if let Err(e) = self.allowed_roots.refresh().await {
                tracing::warn!(
                    error = %e,
                    "failed to refresh file-access allowed roots after settings update"
                );
            }
        }

        if matches!(category, Some(SettingsCategory::Vault) | None) {
            self.vault_watcher.reconfigure().await;
        }

        // Finder switches, the SearXNG instance, the contact and the archive
        // switch take effect from the next search, with no restart.
        if matches!(category, Some(SettingsCategory::Sourcing) | None) {
            crate::features::web::sources::reload(
                &self.web_service,
                self.settings_repository.as_ref(),
                self.credentials.as_ref(),
            )
            .await;
        }

        // Search settings (document summaries toggle and vector storage
        // compression) take effect immediately without restarting Lattice.
        if matches!(category, Some(SettingsCategory::Search) | None) {
            match self.settings_repository.get_all().await {
                Ok(settings) => {
                    let app = self.app_handle.read().clone();
                    if let Err(error) = crate::features::summaries::di::sync_summary_tier_state(
                        &self.summary_tier,
                        self.runtime_index.identity(),
                        lattice_core::application::ports::VectorSearchPort::dimension(
                            self.runtime_index.as_ref(),
                        ),
                        &self.database,
                        &self.data_dir,
                        &self.background,
                        app,
                        settings.search.summary_index_enabled,
                    )
                    .await
                    {
                        tracing::warn!(
                            %error,
                            "Failed to synchronize summary tier after search settings update"
                        );
                    }

                    let loaded_embedding = self.embedding_runtime.current_model();
                    let active_dim = loaded_embedding
                        .as_ref()
                        .filter(|m| m.load_failure().is_none())
                        .map(|m| m.dimension())
                        .or_else(|| {
                            self.runtime_index.is_bound().then(|| {
                                lattice_core::application::ports::VectorSearchPort::dimension(
                                    self.runtime_index.as_ref(),
                                )
                            })
                        });
                    let next_compression =
                        crate::interfaces::di::modules::search::resolve_vector_compression(
                            &self.database,
                            &settings.search,
                            active_dim,
                        )
                        .await;
                    if next_compression != self.runtime_index.compression() {
                        if let Some(model) = loaded_embedding.filter(|m| m.load_failure().is_none())
                        {
                            if let Err(error) = self
                                .runtime_index
                                .bind_with_compression(model.as_ref(), Some(next_compression))
                                .await
                            {
                                tracing::warn!(
                                    %error,
                                    "Failed to hot-rebind vector index compression after settings update"
                                );
                            } else {
                                self.query_cache.clear();
                                tracing::info!(
                                    "Vector index compression hot-rebound without restart"
                                );
                            }
                        } else {
                            self.runtime_index.set_compression(next_compression);
                            self.query_cache.clear();
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "Could not re-read search settings after update"
                    );
                }
            }
        }

        // Only LLM settings (or a global / no-category mutation, which could
        // touch anything) reach a loaded model; a search-config change must
        // not cost the next chat turn a reload.
        let touched_llm = matches!(category, Some(SettingsCategory::Llm) | None);

        if touched_llm {
            // Re-read what was written; compare it with what was there, so
            // only the models whose client or server it changes are dropped.
            // Best-effort: log but don't fail.
            match self.settings_repository.get_all().await {
                Ok(settings) => {
                    if let Some(previous) = &hints.previous_llm {
                        if previous.learning_model != settings.llm.learning_model {
                            tracing::info!(
                                from = ?previous.learning_model.as_ref().map(ToString::to_string),
                                to = ?settings.llm.learning_model.as_ref().map(ToString::to_string),
                                "settings.learning_model_set"
                            );
                        }
                    }
                    self.llm_instances
                        .invalidate(&InvalidationCause::SettingsChanged {
                            previous: hints.previous_llm.map(Box::new),
                            current: Some(Box::new(settings.llm.clone())),
                        });
                    let custom_tool_map: std::collections::HashMap<
                        String,
                        lattice_core::application::contracts::settings::CustomToolSettingsDto,
                    > = settings
                        .llm
                        .custom_tools
                        .into_iter()
                        .filter(|tool| tool.enabled)
                        .map(|tool| (tool.name.clone(), tool))
                        .collect();
                    self.function_executor.set_custom_tools(custom_tool_map);
                }
                Err(error) => {
                    // Unread, the change cannot be compared: every loaded
                    // model may be stale.
                    self.llm_instances
                        .invalidate(&InvalidationCause::SettingsChanged {
                            previous: hints.previous_llm.map(Box::new),
                            current: None,
                        });
                    tracing::warn!(
                        "Failed to refresh custom tools after settings update; \
                         keeping previous configuration: {error}"
                    );
                }
            }
        }
    }
}
