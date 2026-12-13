//! Summaries feature dependency injection. The tier is opt-in and off by
//! default, so nothing is built until [`register`] runs with `enabled: true`.
//! Summary vectors live in `summaries-<identity>.usearch` beside the chunk
//! index, keyed by the same identity, so a model switch starts an empty index
//! and prunes the old rows. One `USearchVectorIndex` per path is shared
//! app-wide through [`SummaryTier`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;

use crate::features::summaries::repository::{SqliteSummaryRepository, SummaryRepositoryPort};
use crate::features::summaries::runtime::SummaryRuntimePort;
use crate::features::summaries::search::SummarySearch;
use crate::features::summaries::source::SqliteSummarySource;
use crate::features::summaries::trigger::SummaryTrigger;
use crate::features::summaries::use_cases::GenerateDocumentSummariesUseCase;
use crate::infrastructure::vector_index::USearchVectorIndex;
use crate::interfaces::di::Container;
use lattice_core::application::ports::vector_search_port::VectorSearchPort;
use lattice_core::application::ports::{EmbeddingPort, LLMPort};
use lattice_core::shared::error::{AppError, Result};

/// Summary index file for one embedding identity.
pub fn summary_index_path(data_dir: &Path, identity: &str) -> PathBuf {
    data_dir.join(format!("summaries-{}.usearch", identity.replace(':', "-")))
}

/// The summary tier's state for one app, owned by the container: the trigger
/// indexing reports to, and the summary indexes open in memory.
#[derive(Default)]
pub struct SummaryTier {
    trigger: Arc<SummaryTrigger>,
    indexes: Mutex<HashMap<PathBuf, Weak<USearchVectorIndex>>>,
}

impl SummaryTier {
    pub fn new() -> Self {
        Self::default()
    }

    /// What every indexer tells about the documents it commits and deletes.
    pub fn trigger(&self) -> &Arc<SummaryTrigger> {
        &self.trigger
    }

    /// The one summary index for `path`, opened on first use.
    fn shared_index(&self, path: PathBuf, dimension: usize) -> Result<Arc<dyn VectorSearchPort>> {
        let mut cache = self
            .indexes
            .lock()
            .map_err(|_| AppError::InternalError("summary index cache poisoned".into()))?;
        cache.retain(|_, index| index.strong_count() > 0);
        if let Some(index) = cache.get(&path).and_then(Weak::upgrade) {
            return Ok(index as Arc<dyn VectorSearchPort>);
        }
        let index = Arc::new(
            USearchVectorIndex::open_or_create(dimension, path.clone())?.with_coalesced_saves(),
        );
        cache.insert(path, Arc::downgrade(&index));
        Ok(index as Arc<dyn VectorSearchPort>)
    }
}

/// Resolves the utility model and embedder through the container in Tauri
/// state, which is where their caches and load-once semantics live.
struct StateRuntime {
    app: Option<tauri::AppHandle>,
}

#[async_trait]
impl SummaryRuntimePort for StateRuntime {
    async fn utility_llm(&self) -> Option<Arc<dyn LLMPort>> {
        let app = self.app.as_ref()?;
        let container = tauri::Manager::try_state::<Container>(app)?;
        container.get_or_load_utility_llm().await.ok().flatten()
    }

    async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
        let app = self.app.as_ref()?;
        let container = tauri::Manager::try_state::<Container>(app)?;
        container.get_or_load_embedding().await.ok()
    }
}

/// Synchronize the document/section summary tier at startup or live at runtime
/// (when toggling `summary_index_enabled` in Settings or switching the active
/// embedding model) — zero restart required.
pub(crate) async fn sync_summary_tier_state(
    tier: &SummaryTier,
    identity: Option<String>,
    dimension: usize,
    database: &lattice_core::shared::persistence::Database,
    data_dir: &Path,
    background: &Arc<lattice_core::shared::runtime::background::BackgroundTasks>,
    app: Option<tauri::AppHandle>,
    enabled: bool,
) -> Result<()> {
    if !enabled {
        tier.trigger().clear_post_index_hook();
        tracing::info!("Summary tier disabled live");
        return Ok(());
    }
    let Some(identity) = identity else {
        tier.trigger().clear_post_index_hook();
        tracing::info!("Summary tier idle: no active embedding model to key its index by");
        return Ok(());
    };
    let repository: Arc<dyn SummaryRepositoryPort> =
        Arc::new(SqliteSummaryRepository::new(database.clone()));
    // Rows under a superseded identity point into a vector index that no longer
    // exists. Dropping them is the same "rebuild rather than mix vector spaces"
    // rule the chunk index follows.
    let pruned = repository.prune_other_identities(&identity).await?;
    if pruned > 0 {
        tracing::info!(pruned, "Dropped summaries from a previous embedding model");
    }
    let index = tier.shared_index(summary_index_path(data_dir, &identity), dimension)?;
    tier.trigger().register_post_index_hook(
        Arc::new(GenerateDocumentSummariesUseCase::new(
            true,
            identity.clone(),
            Arc::new(SqliteSummarySource::new(database.clone())),
            repository,
            index,
            Arc::new(StateRuntime { app }),
        )),
        database.clone(),
        background,
    );
    tracing::info!(%identity, "Summary tier enabled live");
    Ok(())
}

/// Wire the document/section summary tier.
///
/// Call at startup or whenever `summary_index_enabled` or the active embedding
/// model changes. With `enabled: false` (the default) it clears any previously
/// installed hook and returns; nothing is read, opened, or generated.
pub async fn register(app: tauri::AppHandle, enabled: bool) -> Result<()> {
    let Some(container) = tauri::Manager::try_state::<Container>(&app) else {
        if !enabled {
            return Ok(());
        }
        return Err(AppError::InvalidState(
            "Summary tier registered before the container reached Tauri state".into(),
        ));
    };
    sync_summary_tier_state(
        container.summary_tier(),
        container.search.embedding_identity(),
        container.search.vector_search().dimension(),
        container.database(),
        container.core.data_dir(),
        container.core.background(),
        Some(app.clone()),
        enabled,
    )
    .await
}

/// Summaries' registrar surface on `Container`.
impl Container {
    /// The summary tier's trigger and open indexes: one per app, shared by
    /// the indexers that report to it and the turns that search it.
    pub fn summary_tier(&self) -> &Arc<SummaryTier> {
        &self.summary_tier
    }

    /// Synchronize the summary tier's live post-index hook with `enabled` and
    /// the currently bound embedding identity without restarting Lattice.
    pub async fn sync_summary_tier(&self, enabled: bool) -> Result<()> {
        sync_summary_tier_state(
            self.summary_tier(),
            self.search.embedding_identity(),
            self.search.vector_search().dimension(),
            self.database(),
            self.core.data_dir(),
            self.core.background(),
            self.app_handle.clone(),
            enabled,
        )
        .await
    }

    /// The summary retrieval tier, or `None` when it has nothing to offer.
    ///
    /// `None` is the default and the common case: no active embedding model,
    /// or no summaries stored under it. The check is one indexed `COUNT`, so a
    /// vault with the tier switched off pays nothing per turn.
    pub async fn summary_search(&self) -> Option<Arc<SummarySearch>> {
        let identity = self.search.embedding_identity()?;
        let repository: Arc<dyn SummaryRepositoryPort> =
            Arc::new(SqliteSummaryRepository::new(self.database().clone()));
        match repository.count_for_identity(&identity).await {
            Ok(0) => return None,
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "Could not read summary counts; skipping summary tier");
                return None;
            }
        }
        let index = self
            .summary_tier()
            .shared_index(
                summary_index_path(self.core.data_dir(), &identity),
                self.search.vector_search().dimension(),
            )
            .map_err(|error| tracing::warn!(%error, "Could not open the summary index"))
            .ok()?;
        let embedder = self
            .get_or_load_embedding()
            .await
            .map_err(|error| tracing::warn!(%error, "Summary tier has no embedder"))
            .ok()?;
        Some(Arc::new(SummarySearch::new(index, repository, embedder)))
    }
}
