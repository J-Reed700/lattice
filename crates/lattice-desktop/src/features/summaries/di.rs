//! Summaries feature dependency injection. The tier is opt-in and off by
//! default, so nothing is built until [`register`] runs with `enabled: true`.
//! Summary vectors live in `summaries-<identity>.usearch` beside the chunk
//! index, keyed by the same identity, so a model switch starts an empty index
//! and prunes the old rows. One `USearchVectorIndex` per path is shared
//! app-wide through [`SummaryTier`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use parking_lot::Mutex;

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
use lattice_core::shared::runtime::try_blocking;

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

    /// Prune dead cache entries and return a live index for `path` if present.
    fn lookup_cached(
        cache: &mut HashMap<PathBuf, Weak<USearchVectorIndex>>,
        path: &Path,
    ) -> Option<Arc<USearchVectorIndex>> {
        cache.retain(|_, index| index.strong_count() > 0);
        cache.get(path).and_then(Weak::upgrade)
    }

    /// The one summary index for `path`, opened on first use off the async
    /// worker thread.
    async fn shared_index(
        &self,
        path: PathBuf,
        dimension: usize,
    ) -> Result<Arc<dyn VectorSearchPort>> {
        {
            let mut cache = self.indexes.lock();
            if let Some(index) = Self::lookup_cached(&mut cache, &path) {
                return Ok(index as Arc<dyn VectorSearchPort>);
            }
        }
        let open_path = path.clone();
        let opened = try_blocking("summary index open", move || {
            USearchVectorIndex::open_or_create(dimension, open_path)
                .map(USearchVectorIndex::with_coalesced_saves)
        })
        .await?;

        let mut cache = self.indexes.lock();
        if let Some(existing) = Self::lookup_cached(&mut cache, &path) {
            return Ok(existing as Arc<dyn VectorSearchPort>);
        }
        let index = Arc::new(opened);
        cache.insert(path, Arc::downgrade(&index));
        Ok(index as Arc<dyn VectorSearchPort>)
    }

    /// Persist every open, dirty summary index to disk before process exit.
    ///
    /// Summary indexes use `SavePolicy::Coalesced` so batch indexing does not
    /// rewrite the HNSW graph after every summary; shutdown calls this so those
    /// vectors are never silently lost when Tauri exits without dropping
    /// managed state.
    pub async fn flush_all(&self) -> Result<usize> {
        let dirty: Vec<Arc<USearchVectorIndex>> = {
            let mut cache = self.indexes.lock();
            cache.retain(|_, index| index.strong_count() > 0);
            cache
                .values()
                .filter_map(Weak::upgrade)
                .filter(|index| index.is_dirty())
                .collect()
        };
        if dirty.is_empty() {
            return Ok(0);
        }
        try_blocking("summary index flush", move || {
            let mut flushed = 0usize;
            for index in dirty {
                index.save_to_disk()?;
                flushed += 1;
            }
            Ok(flushed)
        })
        .await
    }
}

/// Resolves the utility model and embedder through the container in Tauri
/// state, which is where their caches and load-once semantics live.
struct StateRuntime {
    app: tauri::AppHandle,
}

#[async_trait]
impl SummaryRuntimePort for StateRuntime {
    async fn utility_llm(&self) -> Option<Arc<dyn LLMPort>> {
        let container = tauri::Manager::try_state::<Container>(&self.app)?;
        container.get_or_load_utility_llm().await.ok().flatten()
    }

    async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
        let container = tauri::Manager::try_state::<Container>(&self.app)?;
        container.get_or_load_embedding().await.ok()
    }
}

/// Wire the document/section summary tier.
///
/// Call once, after the container has been placed in Tauri state. With
/// `enabled: false` (the default) it clears any previously installed hook and
/// returns; nothing is read, opened, or generated.
pub async fn register(app: tauri::AppHandle, enabled: bool) -> Result<()> {
    let Some(container) = tauri::Manager::try_state::<Container>(&app) else {
        if !enabled {
            return Ok(());
        }
        return Err(AppError::InvalidState(
            "Summary tier registered before the container reached Tauri state".into(),
        ));
    };
    let tier = container.summary_tier();
    if !enabled {
        tier.trigger().clear_post_index_hook();
        return Ok(());
    }
    let Some(identity) = container.search.embedding_identity() else {
        tracing::info!("Summary tier idle: no active embedding model to key its index by");
        return Ok(());
    };
    let repository: Arc<dyn SummaryRepositoryPort> =
        Arc::new(SqliteSummaryRepository::new(container.database().clone()));
    // Rows under a superseded identity point into a vector index that no longer
    // exists. Dropping them is the same "rebuild rather than mix vector spaces"
    // rule the chunk index follows.
    let pruned = repository.prune_other_identities(&identity).await?;
    if pruned > 0 {
        tracing::info!(pruned, "Dropped summaries from a previous embedding model");
    }
    let index = tier
        .shared_index(
            summary_index_path(container.core.data_dir(), &identity),
            container.search.vector_search().dimension(),
        )
        .await?;
    tier.trigger().register_post_index_hook(
        Arc::new(GenerateDocumentSummariesUseCase::new(
            true,
            identity.clone(),
            Arc::new(SqliteSummarySource::new(container.database().clone())),
            repository,
            index,
            Arc::new(StateRuntime { app: app.clone() }),
        )),
        container.database().clone(),
        container.core.background(),
    );
    tracing::info!(%identity, "Summary tier enabled");
    Ok(())
}

/// Summaries' registrar surface on `Container`.
impl Container {
    /// The summary tier's trigger and open indexes: one per app, shared by
    /// the indexers that report to it and the turns that search it.
    pub fn summary_tier(&self) -> &Arc<SummaryTier> {
        &self.summary_tier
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
            .await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn flush_all_persists_coalesced_summary_vectors_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = summary_index_path(dir.path(), "test-model:v1");
        let tier = SummaryTier::new();
        let index = tier.shared_index(path.clone(), 4).await.unwrap();
        index
            .add_embedding_with_content(
                "summary-1".to_string(),
                vec![1.0, 0.0, 0.0, 0.0],
                "summary text".to_string(),
                "summary-1".to_string(),
                "doc-1".to_string(),
            )
            .unwrap();

        let flushed = tier.flush_all().await.unwrap();
        assert_eq!(flushed, 1);

        // Re-opening from disk must see the persisted summary vector.
        let reopened = USearchVectorIndex::open_or_create(4, path).unwrap();
        assert_eq!(reopened.count(), 1);
    }
}
