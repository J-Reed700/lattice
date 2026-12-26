//! A shared index handle that binds or hot-rebinds embedding models at
//! runtime without restarting Lattice.
use super::IndexPersistence;
use lattice_core::application::contracts::search::engine::SearchResult;
use lattice_core::application::contracts::search::SearchResultRecord;
use lattice_core::application::ports::vector_search_port::VectorIndexEntry;
use lattice_core::application::ports::{
    EmbeddingIndexBinding, EmbeddingPort, SearchServiceTrait, VectorSearchPort,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;
use lattice_index::vector_index::{USearchVectorIndex, VectorIndexCompression};
use lattice_store::embedding::{generation, prepare};
use parking_lot::RwLock;
use std::{collections::HashSet, path::PathBuf, sync::Arc};

/// The name every file of one vector space shares: the embedding identity,
/// plus the compression layout when there is one, because a compression switch
/// reshapes stored vectors as completely as a model change does. `None`
/// contributes no suffix, so an uncompressed vault keeps its filenames.
pub fn generation_name(identity: Option<&str>, compression: &VectorIndexCompression) -> String {
    let generation = match identity {
        Some(id) => id.replace(':', "-"),
        None => "unconfigured".to_string(),
    };
    match compression.layout_token() {
        Some(layout) => format!("{generation}-{layout}"),
        None => generation,
    }
}

struct BoundIndex {
    identity: String,
    path: PathBuf,
    index: Arc<USearchVectorIndex>,
    persistence: Option<Arc<IndexPersistence>>,
    persistence_task: Option<tokio::task::JoinHandle<()>>,
}

pub struct RuntimeVectorIndex {
    initial: Arc<USearchVectorIndex>,
    bound: RwLock<Option<BoundIndex>>,
    rebind_lock: tokio::sync::Mutex<()>,
    path: PathBuf,
    compression: VectorIndexCompression,
    /// The database each bind prepares and restores its generation from.
    database: Database,
    /// Where the persistence worker runs, so shutdown and rebind flush and stop it.
    background: Arc<BackgroundTasks>,
}

impl RuntimeVectorIndex {
    pub fn new(
        initial: Arc<USearchVectorIndex>,
        identity: Option<String>,
        path: PathBuf,
        compression: VectorIndexCompression,
        persistence: Option<Arc<IndexPersistence>>,
        database: Database,
        background: Arc<BackgroundTasks>,
    ) -> Self {
        let initial_path = persistence
            .as_ref()
            .map_or_else(|| path.clone(), |p| p.index_path().to_path_buf());
        let bound = identity.map(|identity| BoundIndex {
            identity,
            path: initial_path,
            index: Arc::clone(&initial),
            persistence,
            persistence_task: None,
        });
        Self {
            initial,
            bound: RwLock::new(bound),
            rebind_lock: tokio::sync::Mutex::new(()),
            path,
            compression,
            database,
            background,
        }
    }

    pub fn identity(&self) -> Option<String> {
        self.bound
            .read()
            .as_ref()
            .map(|bound| bound.identity.clone())
    }

    /// Writes the index and its manifest. `None` until a model is bound.
    /// Shutdown flushes through it so coalesced saves are not lost.
    pub fn persistence(&self) -> Option<Arc<IndexPersistence>> {
        self.bound
            .read()
            .as_ref()
            .and_then(|bound| bound.persistence.clone())
    }

    pub fn current(&self) -> Arc<USearchVectorIndex> {
        self.bound
            .read()
            .as_ref()
            .map(|bound| Arc::clone(&bound.index))
            .unwrap_or_else(|| Arc::clone(&self.initial))
    }

    /// Called inside the embedding loader's single-flight operation, before it
    /// publishes a ready model. All search and indexing consumers share this
    /// handle; switching embedding models at runtime hot-rebinds to the new
    /// model's generation and flushes/stops the previous persistence worker.
    pub async fn bind_first(&self, model: &dyn EmbeddingPort) -> Result<()> {
        let _rebind = self.rebind_lock.lock().await;
        let identity = model.model_identity();
        let dimension = model.dimension();
        {
            let guard = self.bound.read();
            if let Some(current) = guard.as_ref() {
                if current.identity == identity && current.index.dimension() == dimension {
                    return Ok(());
                }
            }
        }

        let pool = &self.database;
        prepare::prepare(pool, model).await?;
        // Opened exactly as startup opens a bound index — same file name, same
        // compression, coalesced saves and streaming page-by-page restore — so
        // the next launch finds this index trustworthy instead of rebuilding it.
        let generation = generation_name(Some(&identity), &self.compression);
        let path = self
            .path
            .with_file_name(format!("usearch-{generation}.usearch"));

        // When hot-rebinding to the same on-disk path (e.g. same model identity
        // with a new vector dimension), stop and drain the superseded
        // persistence worker and suppress drop-time flushes on the superseded
        // index BEFORE wiping or rebuilding `path` so old-dimension data can
        // never overwrite the rebuilt index.
        let same_path_previous = {
            let mut guard = self.bound.write();
            if guard.as_ref().is_some_and(|current| current.path == path) {
                guard.as_mut().map(|current| {
                    (
                        Arc::clone(&current.index),
                        current.persistence.take(),
                        current.persistence_task.take(),
                    )
                })
            } else {
                None
            }
        };
        if let Some((old_index, old_persistence, old_task)) = same_path_previous {
            if let Some(old_persistence) = old_persistence {
                old_persistence.stop_and_discard().await;
                drop(old_persistence);
            }
            if let Some(task) = old_task {
                let _ = task.await;
            }
            old_index.discard_pending_saves();
        }

        let compression = self.compression.clone();
        let open_path = path.clone();
        let index = tokio::task::spawn_blocking(move || {
            let _layout = lattice_index::vector_index::ensure_index_layout_match(
                &open_path,
                dimension,
                &compression,
            )?;
            let index = USearchVectorIndex::open_or_create_with_compression(
                dimension,
                open_path,
                compression,
            )?
            .with_coalesced_saves();
            Ok::<_, AppError>(Arc::new(index))
        })
        .await
        .map_err(|e| {
            AppError::InternalError(format!("Vector index initialization failed: {e}"))
        })??;

        let restore = |cursor: String| {
            let database = pool.clone();
            let identity = identity.clone();
            async move { generation::restore_page(&database, &identity, dimension, &cursor, 128).await }
        };
        super::persistence::open_or_rebuild_streaming(
            &index,
            pool,
            &path,
            &identity,
            &generation,
            dimension,
            restore,
        )
        .await?;

        let persistence = Arc::new(IndexPersistence::new(
            Arc::clone(&index),
            pool.clone(),
            identity.clone(),
            generation,
            dimension,
            path.clone(),
        ));
        let persistence_task = self
            .background
            .spawn(Arc::clone(&persistence).run(self.background.token()));

        let previous = {
            let mut guard = self.bound.write();
            guard.replace(BoundIndex {
                identity,
                path: path.clone(),
                index,
                persistence: Some(persistence),
                persistence_task,
            })
        };

        if let Some(previous) = previous {
            let shared_path = previous.path == path;
            if shared_path {
                previous.index.discard_pending_saves();
            }
            if let Some(old_persistence) = previous.persistence {
                if shared_path {
                    old_persistence.stop_and_discard().await;
                } else {
                    old_persistence.stop();
                    if let Err(error) = old_persistence.flush_if_dirty().await {
                        tracing::warn!(
                            %error,
                            identity = %previous.identity,
                            "Failed to flush superseded vector index during hot-rebind"
                        );
                    }
                }
                drop(old_persistence);
            }
            if let Some(task) = previous.persistence_task {
                let _ = task.await;
            }
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl EmbeddingIndexBinding for RuntimeVectorIndex {
    async fn bind_first(&self, model: &dyn EmbeddingPort) -> Result<()> {
        RuntimeVectorIndex::bind_first(self, model).await
    }
}

impl VectorSearchPort for RuntimeVectorIndex {
    fn search(&self, query: &[f32], k: usize, threshold: f32) -> Result<Vec<SearchResultRecord>> {
        VectorSearchPort::search(self.current().as_ref(), query, k, threshold)
    }
    fn search_scoped(
        &self,
        query: &[f32],
        k: usize,
        threshold: f32,
        allowed: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        self.current().search_scoped(query, k, threshold, allowed)
    }
    fn search_excluded(
        &self,
        query: &[f32],
        k: usize,
        threshold: f32,
        excluded: &HashSet<String>,
    ) -> Result<Vec<SearchResultRecord>> {
        self.current()
            .search_excluded(query, k, threshold, excluded)
    }
    fn add_embedding(&self, id: String, embedding: Vec<f32>) -> Result<()> {
        self.current().add_embedding(id, embedding)
    }
    fn add_embedding_with_content(
        &self,
        id: String,
        embedding: Vec<f32>,
        content: String,
        chunk_id: String,
        document_id: String,
    ) -> Result<()> {
        self.current()
            .add_embedding_with_content(id, embedding, content, chunk_id, document_id)
    }
    fn publish_embeddings(&self, entries: Vec<VectorIndexEntry>) -> Result<()> {
        self.current().publish_embeddings(entries)
    }
    fn remove_embedding(&self, id: &str) -> Result<()> {
        self.current().remove_embedding(id)
    }
    fn remove_embeddings(&self, ids: &[String]) -> Result<()> {
        self.current().remove_embeddings(ids)
    }
    fn clear(&self) -> Result<()> {
        self.current().clear()
    }
    fn count(&self) -> usize {
        self.current().count()
    }
    fn dimension(&self) -> usize {
        self.current().dimension()
    }
}

#[async_trait::async_trait]
impl SearchServiceTrait for RuntimeVectorIndex {
    fn search(&self, query: &[f32], k: usize) -> Result<Vec<SearchResult>> {
        SearchServiceTrait::search(self.current().as_ref(), query, k)
    }
    async fn search_with_metadata(&self, query: &[f32], k: usize) -> Result<Vec<SearchResult>> {
        self.current().search_with_metadata(query, k).await
    }
    fn search_with_threshold(
        &self,
        query: &[f32],
        k: usize,
        threshold: f32,
    ) -> Result<Vec<SearchResult>> {
        self.current().search_with_threshold(query, k, threshold)
    }
    fn batch_search(&self, queries: &[Vec<f32>], k: usize) -> Result<Vec<Vec<SearchResult>>> {
        self.current().batch_search(queries, k)
    }
}
