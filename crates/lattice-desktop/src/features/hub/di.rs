//! Memory Hub dependency wiring and mount entry point.
//!
//! This is the only file in `features::hub` that names `interfaces::di::Container`
//! and adds the single `Container::hub()` accessor (design §12).

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_reader::CasBlobReader;
use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::ingestor::{AdoptedDocumentIndexer, CasHubIngestor};
use crate::features::hub::manifest_adapter::SqlDocumentManifest;
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_sync_feed::SqlMemorySyncFeed;
use crate::features::hub::memory_writer::SqlMemoryWriter;
use crate::features::hub::provenance_lookup::SqlProvenanceLookup;
use crate::features::hub::repository::grant_store::SqlGrantStore;
use crate::features::hub::review_queue::SqlReviewQueue;
use crate::features::hub::search_adapter::HubPassageSearch;
use crate::features::hub::source_reader::HubSourceReader;
use crate::interfaces::di::Container;
use async_trait::async_trait;
use axum::Router;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::Result;
use lattice_core::shared::runtime::background::BackgroundTasks;
use lattice_hub::domain::{InstanceId, Sensitivity};
use lattice_hub::ports::{
    AuditLog, BlobReader, BlobStaging, DocumentManifest, GrantStore, Ingestor, MemoryRecall,
    MemorySyncFeed, MemoryWriter, PassageSearch, ProvenanceLookup, ReviewQueue, SourceReader,
};
use lattice_hub::{Hub, HubSettings, MemoryWritePorts, ReadPorts, SyncPorts, UplinkPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

/// Maximum concurrent background document reindex tasks started by the Hub.
///
/// Bound dictated by local CPU/RAM and SQLite single-writer contention during
/// extraction and embedding so bulk Hub pull sync or spoke imports cannot
/// trigger an unbounded task storm. Only the running work is bounded, not the
/// ids waiting for it (see [`ReindexQueue`]).
pub(crate) const HUB_REINDEX_MAX_CONCURRENCY: usize = 2;

/// Maximum time [`HubHandle::shutdown`] waits for in-flight document reindex
/// tasks to finish extraction, embedding, and SQLite persistence before
/// aborting hung work so process exit never stalls indefinitely.
pub(crate) const HUB_REINDEX_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// Configuration for mounting the Memory Hub HTTP router.
#[derive(Clone)]
pub struct HubConfig {
    /// Stable identity of this Lattice instance stamped into fallback provenance.
    pub instance_id: InstanceId,
    /// Sensitivity applied to unfiled documents (zero space memberships).
    pub default_vault_sensitivity: Sensitivity,
    /// `Host` and `Origin` allowlist policy guarding `/mcp` and `/v1/blobs`.
    pub security: OriginHostPolicy,
    /// Timeout and runtime settings passed to [`Hub`].
    pub settings: HubSettings,
    /// Optional override for staged-blob directory/limits/TTL (defaults to
    /// `data_dir/hub_staging` with documented 256 MiB / 2 GiB / 24h bounds).
    pub staging: Option<BlobStagingConfig>,
    /// Optional callback notifying the host to index newly adopted documents.
    pub indexer: Option<Arc<dyn AdoptedDocumentIndexer>>,
}

impl std::fmt::Debug for HubConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubConfig")
            .field("instance_id", &self.instance_id)
            .field("default_vault_sensitivity", &self.default_vault_sensitivity)
            .field("security", &self.security)
            .field("settings", &self.settings)
            .field("staging", &self.staging)
            .field("has_indexer", &self.indexer.is_some())
            .finish()
    }
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            instance_id: lattice_hub::generate_instance_id(),
            default_vault_sensitivity: Sensitivity::Personal,
            security: OriginHostPolicy::loopback(),
            settings: HubSettings::default(),
            staging: None,
            indexer: None,
        }
    }
}

/// Mounted hub HTTP router plus lifecycle handles for graceful shutdown.
pub struct HubHandle {
    /// `axum::Router` serving stateless Streamable HTTP `/mcp`, `/v1/blobs`, and `/health`.
    pub router: Router,
    /// Core `Hub` façade (useful for in-process callers/tests).
    pub hub: Hub,
    /// Staged blob store handle (for explicit sweeps/inspection).
    pub staging: FsBlobStaging,
    /// Cancellation token callers can signal on shutdown.
    pub shutdown_token: CancellationToken,
    sweep_task: JoinHandle<()>,
    reindex: Option<Arc<ContainerReindexAdapter>>,
    audit: BatchedAuditLog,
}

impl HubHandle {
    /// Returns the default supervised reindex adapter owned by this hub handle,
    /// when `HubConfig::indexer` was not overridden.
    pub(crate) fn reindex_adapter(&self) -> Option<Arc<ContainerReindexAdapter>> {
        self.reindex.clone()
    }

    /// Triggers cancellation, stops the periodic staging sweep, drains
    /// in-flight adopted-document indexing tasks up to the shutdown timeout,
    /// and drains all queued audit records to SQLite.
    pub async fn shutdown(self) {
        self.shutdown_token.cancel();
        if let Err(err) = self.sweep_task.await {
            tracing::warn!(error = %err, "Hub staging sweep task exited abnormally");
        }
        if let Some(reindex) = self.reindex {
            reindex.shutdown().await;
        }
        self.audit.shutdown().await;
    }
}

/// Mounts the Memory Hub over `container`'s existing database, content-addressed
/// storage, vector index, embedder, and `HybridSearchFactory`.
pub fn mount_hub(container: &Container, config: HubConfig) -> HubHandle {
    let database = container.database().clone();
    let vector_search = Arc::clone(container.search.vector_search());
    let hybrid_factory = container.search.hybrid_search_factory();
    let content_storage = Arc::clone(container.indexing.content_storage());
    let embedder: Arc<dyn EmbeddingPort> = Arc::new(LazyContainerEmbedder {
        container: container.clone(),
    });

    let search: Arc<dyn PassageSearch> = Arc::new(HubPassageSearch::new(
        database.clone(),
        vector_search,
        embedder,
        hybrid_factory,
        config.default_vault_sensitivity,
        config.instance_id.clone(),
    ));
    let reader: Arc<dyn SourceReader> = Arc::new(HubSourceReader::new(
        database.clone(),
        config.default_vault_sensitivity,
        config.instance_id.clone(),
    ));
    let recall: Arc<dyn MemoryRecall> = Arc::new(HubMemoryRecall::new(
        database.clone(),
        config.instance_id.clone(),
    ));

    let staging_config = config
        .staging
        .unwrap_or_else(|| BlobStagingConfig::for_data_dir(container.core.data_dir()));
    let staging_store = FsBlobStaging::new(database.clone(), staging_config);
    let shutdown_token = CancellationToken::new();
    let (indexer, owned_reindex): (
        Arc<dyn AdoptedDocumentIndexer>,
        Option<Arc<ContainerReindexAdapter>>,
    ) = match config.indexer {
        Some(custom) => (custom, None),
        None => {
            let adapter = Arc::new(ContainerReindexAdapter::new(
                container,
                shutdown_token.clone(),
            ));
            let trait_obj: Arc<dyn AdoptedDocumentIndexer> = adapter.clone();
            (trait_obj, Some(adapter))
        }
    };
    let ingestor_impl = CasHubIngestor::new(
        database.clone(),
        Arc::clone(&content_storage),
        staging_store.clone(),
        config.instance_id.clone(),
    )
    .with_indexer(indexer);

    let review_queue: Arc<dyn ReviewQueue> = Arc::new(SqlReviewQueue::new(database.clone()));
    let provenance_lookup: Arc<dyn ProvenanceLookup> = Arc::new(SqlProvenanceLookup::new(
        database.clone(),
        config.default_vault_sensitivity,
    ));
    let memory_writer: Arc<dyn MemoryWriter> = Arc::new(SqlMemoryWriter::new(
        database.clone(),
        config.instance_id.clone(),
    ));
    let manifest: Arc<dyn DocumentManifest> = Arc::new(SqlDocumentManifest::new(
        database.clone(),
        config.default_vault_sensitivity,
        config.instance_id.clone(),
    ));
    let memory_feed: Arc<dyn MemorySyncFeed> = Arc::new(SqlMemorySyncFeed::new(database.clone()));
    let blob_reader: Arc<dyn BlobReader> = Arc::new(
        CasBlobReader::new(database.clone(), config.default_vault_sensitivity)
            .with_data_dir(container.core.data_dir().clone())
            .with_content_storage(content_storage)
            .with_file_access(Arc::clone(container.core.file_access_config())),
    );

    let audit_writer = BatchedAuditLog::start(database.clone());
    let audit: Arc<dyn AuditLog> = Arc::new(audit_writer.clone());
    let hub = Hub::builder(
        config.instance_id.clone(),
        ReadPorts {
            search,
            reader,
            recall,
        },
        audit,
    )
    .settings(config.settings)
    .with_uplink(UplinkPorts {
        staging: Arc::new(staging_store.clone()) as Arc<dyn BlobStaging>,
        ingestor: Arc::new(ingestor_impl) as Arc<dyn Ingestor>,
    })
    .with_memory_writes(MemoryWritePorts {
        queue: review_queue,
        provenance: provenance_lookup,
        writer: Some(memory_writer),
    })
    .with_sync(SyncPorts {
        manifest,
        memory_feed,
        blobs: blob_reader,
    })
    .build();

    let sweep_task = staging_store.spawn_sweep_loop(shutdown_token.clone());

    let grant_store: Arc<dyn GrantStore> = Arc::new(SqlGrantStore::new(database));
    let authenticator: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(grant_store));
    let router = lattice_mcp::router(hub.clone(), authenticator, config.security);

    HubHandle {
        router,
        hub,
        staging: staging_store,
        shutdown_token,
        sweep_task,
        reindex: owned_reindex,
        audit: audit_writer,
    }
}

/// Single `Container` accessor for the hub feature (design §12).
impl Container {
    pub fn hub(&self, config: HubConfig) -> HubHandle {
        mount_hub(self, config)
    }
}

/// Defers loading the embedding model until a search query runs, so the hub
/// starts cleanly with no embedding model configured (and degrades to lexical
/// search with `Degradation::EmbeddingsUnavailable` when loading fails).
struct LazyContainerEmbedder {
    container: Container,
}

#[async_trait]
impl EmbeddingPort for LazyContainerEmbedder {
    async fn embed_single(&self, text: &str) -> Result<Vec<f32>> {
        self.container
            .get_or_load_embedding()
            .await?
            .embed_single(text)
            .await
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.container
            .get_or_load_embedding()
            .await?
            .embed_batch(texts)
            .await
    }

    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.container
            .get_or_load_embedding()
            .await?
            .embed_query(text)
            .await
    }

    fn model_identity(&self) -> String {
        self.container
            .search
            .embedding_identity()
            .unwrap_or_default()
    }

    fn dimension(&self) -> usize {
        self.container.search.vector_search().dimension()
    }

    async fn is_ready(&self) -> Result<bool> {
        match self.container.get_or_load_embedding().await {
            Ok(model) => model.is_ready().await,
            Err(_) => Ok(false),
        }
    }
}

#[async_trait]
trait ReindexRunner: Send + Sync {
    async fn reindex(&self, document_id: &str) -> Result<()>;
}

struct ContainerReindexRunner {
    container: Container,
}

#[async_trait]
impl ReindexRunner for ContainerReindexRunner {
    async fn reindex(&self, document_id: &str) -> Result<()> {
        self.container
            .reindex_document_use_case()
            .execute(document_id.to_owned())
            .await
            .map(|_| ())
    }
}

/// Supervised worker queue driving adopted-document reindexing.
///
/// Replaces detached per-document `tokio::spawn` calls with a single
/// [`BackgroundTasks`]-supervised dispatcher that enforces a concurrency cap
/// via a `JoinSet` and drains in-flight work up to `drain_timeout` on shutdown.
///
/// Indexing work is bounded; the list of ids waiting for it is not. An id is
/// about 36 bytes and names a document that is already committed, so queueing
/// must neither wait nor drop it: waiting for room would run an import past the
/// Hub's request timeout and report a failure for a document that was saved.
#[derive(Clone)]
struct ReindexQueue {
    sender: mpsc::UnboundedSender<String>,
    shutdown: CancellationToken,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl ReindexQueue {
    fn start(
        background: &BackgroundTasks,
        shutdown: CancellationToken,
        runner: Arc<dyn ReindexRunner>,
        max_concurrency: usize,
        drain_timeout: Duration,
    ) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let worker_shutdown = shutdown.clone();
        let bg_cancel = background.token();
        let handle = background.spawn(run_reindex_dispatcher(
            receiver,
            worker_shutdown,
            bg_cancel,
            runner,
            max_concurrency.max(1),
            drain_timeout,
        ));
        Self {
            sender,
            shutdown,
            worker: Arc::new(Mutex::new(handle)),
        }
    }

    /// Lists a document for indexing without waiting. `false` once the queue is
    /// shutting down or its dispatcher has stopped.
    fn enqueue(&self, document_id: &str) -> bool {
        !self.shutdown.is_cancelled() && self.sender.send(document_id.to_owned()).is_ok()
    }

    async fn shutdown(&self) {
        self.shutdown.cancel();
        let handle = self.worker.lock().await.take();
        if let Some(handle) = handle {
            if let Err(err) = handle.await {
                tracing::warn!(error = %err, "Hub reindex dispatcher task exited abnormally");
            }
        }
    }
}

fn log_reindex_join_error(result: std::result::Result<(), tokio::task::JoinError>) {
    if let Err(err) = result {
        if !err.is_cancelled() {
            tracing::warn!(error = %err, "Hub document reindex worker task panicked");
        }
    }
}

async fn run_reindex_dispatcher(
    mut receiver: mpsc::UnboundedReceiver<String>,
    shutdown: CancellationToken,
    bg_cancel: CancellationToken,
    runner: Arc<dyn ReindexRunner>,
    max_concurrency: usize,
    drain_timeout: Duration,
) {
    let mut in_flight: JoinSet<()> = JoinSet::new();

    loop {
        if in_flight.len() >= max_concurrency {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                () = bg_cancel.cancelled() => break,
                Some(res) = in_flight.join_next() => {
                    log_reindex_join_error(res);
                }
            }
            continue;
        }

        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = bg_cancel.cancelled() => break,
            Some(res) = in_flight.join_next(), if !in_flight.is_empty() => {
                log_reindex_join_error(res);
            }
            maybe_doc = receiver.recv() => {
                match maybe_doc {
                    Some(doc_id) => {
                        let runner = Arc::clone(&runner);
                        in_flight.spawn(async move {
                            if let Err(err) = runner.reindex(&doc_id).await {
                                tracing::warn!(
                                    document_id = %doc_id,
                                    error = %err,
                                    "Failed to index adopted hub document"
                                );
                            }
                        });
                    }
                    None => break,
                }
            }
        }
    }

    // Stop admitting new documents, then drain currently in-flight indexing
    // tasks so active extraction/embedding/SQLite writes finish cleanly.
    receiver.close();
    if !in_flight.is_empty() {
        let drain = async {
            while let Some(res) = in_flight.join_next().await {
                log_reindex_join_error(res);
            }
        };
        if tokio::time::timeout(drain_timeout, drain).await.is_err() {
            tracing::warn!(
                remaining = in_flight.len(),
                timeout_ms = drain_timeout.as_millis() as u64,
                "Timed out draining in-flight hub document indexing tasks; aborting remainder"
            );
            in_flight.abort_all();
            while let Some(res) = in_flight.join_next().await {
                log_reindex_join_error(res);
            }
        }
    }
}

/// Default [`AdoptedDocumentIndexer`] delegating newly adopted hub documents
/// to Lattice's existing `ReindexDocumentUseCase` via `Container` (no direct
/// `features::indexing` dependency).
#[derive(Clone)]
pub(crate) struct ContainerReindexAdapter {
    queue: ReindexQueue,
}

impl ContainerReindexAdapter {
    pub(crate) fn new(container: &Container, shutdown: CancellationToken) -> Self {
        let runner: Arc<dyn ReindexRunner> = Arc::new(ContainerReindexRunner {
            container: container.clone(),
        });
        let queue = ReindexQueue::start(
            container.core.background(),
            shutdown,
            runner,
            HUB_REINDEX_MAX_CONCURRENCY,
            HUB_REINDEX_SHUTDOWN_DRAIN_TIMEOUT,
        );
        Self { queue }
    }

    pub(crate) async fn shutdown(&self) {
        self.queue.shutdown().await;
    }
}

#[async_trait]
impl AdoptedDocumentIndexer for ContainerReindexAdapter {
    async fn queue_indexing(
        &self,
        document_id: &str,
        _library_path: &std::path::Path,
        _target_vault: Option<&str>,
    ) -> bool {
        self.queue.enqueue(document_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::watch;

    struct ConcurrencyProbeRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        completed: AtomicUsize,
        delay: Duration,
    }

    #[async_trait]
    impl ReindexRunner for ConcurrencyProbeRunner {
        async fn reindex(&self, _document_id: &str) -> Result<()> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct GatedRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        started: AtomicUsize,
        completed: AtomicUsize,
        started_tx: mpsc::UnboundedSender<String>,
        release_rx: watch::Receiver<bool>,
    }

    #[async_trait]
    impl ReindexRunner for GatedRunner {
        async fn reindex(&self, document_id: &str) -> Result<()> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            self.started.fetch_add(1, Ordering::SeqCst);
            let _ = self.started_tx.send(document_id.to_owned());
            let mut rx = self.release_rx.clone();
            let _ = rx.wait_for(|&released| released).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn reindex_queue_enforces_max_concurrency() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let runner = Arc::new(ConcurrencyProbeRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            delay: Duration::from_millis(20),
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            2,
            Duration::from_secs(2),
        );

        for i in 0..8 {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        tokio::time::timeout(Duration::from_secs(2), async {
            while runner.completed.load(Ordering::SeqCst) < 8 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all queued docs should complete");

        assert_eq!(runner.completed.load(Ordering::SeqCst), 8);
        assert!(
            runner.peak.load(Ordering::SeqCst) <= 2,
            "peak concurrency exceeded cap: {}",
            runner.peak.load(Ordering::SeqCst)
        );
        assert_eq!(
            runner.peak.load(Ordering::SeqCst),
            2,
            "expected bounded concurrency to saturate cap of 2"
        );

        queue.shutdown().await;
        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_drains_in_flight_on_shutdown_and_rejects_new_work() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            2,
            Duration::from_secs(2),
        );

        // Enqueue 4 docs: 2 start immediately, 2 remain waiting in the list.
        for i in 0..4 {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
                .await
                .expect("2 workers should start")
                .expect("started channel should stay open");
        }

        // Start shutdown while the 2 in-flight tasks are still blocked on the gate.
        let shutdown_queue = queue.clone();
        let shutdown_task = tokio::spawn(async move {
            shutdown_queue.shutdown().await;
        });

        // Give shutdown a moment to cancel the token and enter the drain phase.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            !queue.enqueue("doc-after-shutdown"),
            "enqueue after shutdown must be rejected"
        );
        assert!(
            !shutdown_task.is_finished(),
            "shutdown must wait for in-flight tasks to drain"
        );

        // Release in-flight tasks; shutdown should complete cleanly without starting buffered docs.
        release_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), shutdown_task)
            .await
            .expect("shutdown should finish once in-flight tasks drain")
            .unwrap();

        assert_eq!(runner.started.load(Ordering::SeqCst), 2);
        assert_eq!(runner.completed.load(Ordering::SeqCst), 2);

        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_aborts_hung_tasks_after_drain_timeout() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (_release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            1,
            Duration::from_millis(40),
        );

        assert!(queue.enqueue("hung-doc"));
        tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
            .await
            .expect("worker should start")
            .expect("started channel should stay open");

        // Never release the gate; shutdown must bound its drain and return cleanly.
        tokio::time::timeout(Duration::from_secs(1), queue.shutdown())
            .await
            .expect("shutdown should bound hung tasks via drain_timeout");
        assert_eq!(runner.completed.load(Ordering::SeqCst), 0);

        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_takes_a_large_backlog_while_every_worker_is_blocked() {
        const DOCUMENTS: usize = 1_000;
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            HUB_REINDEX_MAX_CONCURRENCY,
            Duration::from_secs(2),
        );
        let mut processed = std::collections::HashSet::new();

        // Block every worker first, so the rest can only wait in the list.
        for i in 0..HUB_REINDEX_MAX_CONCURRENCY {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }
        for _ in 0..HUB_REINDEX_MAX_CONCURRENCY {
            let id = tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
                .await
                .expect("workers should start")
                .expect("started channel should stay open");
            processed.insert(id);
        }

        // `enqueue` is synchronous, so none of these can wait for a worker.
        for i in HUB_REINDEX_MAX_CONCURRENCY..DOCUMENTS {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        // Let the dispatcher run: it must not start more than the cap.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            runner.started.load(Ordering::SeqCst),
            HUB_REINDEX_MAX_CONCURRENCY
        );

        release_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while processed.len() < DOCUMENTS {
                let id = started_rx
                    .recv()
                    .await
                    .expect("started channel should stay open");
                processed.insert(id);
            }
        })
        .await
        .expect("every queued id should be processed");

        queue.shutdown().await;
        assert_eq!(runner.completed.load(Ordering::SeqCst), DOCUMENTS);
        assert_eq!(
            runner.peak.load(Ordering::SeqCst),
            HUB_REINDEX_MAX_CONCURRENCY
        );

        background.close();
        background.wait().await;
    }
}
