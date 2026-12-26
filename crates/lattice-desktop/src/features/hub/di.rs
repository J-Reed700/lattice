//! Memory Hub dependency wiring and mount entry point.
//!
//! This is the only file in `features::hub` that names `interfaces::di::Container`
//! and adds the single `Container::hub()` accessor (design §12).

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::blob_reader::CasBlobReader;
use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::commands::host_spoke::compose_host_status;
use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::HubHostStatusDto;
use crate::features::hub::ingestor::{AdoptedDocumentIndexer, CasHubIngestor};
use crate::features::hub::manifest_adapter::SqlDocumentManifest;
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::memory_sync_feed::SqlMemorySyncFeed;
use crate::features::hub::memory_writer::SqlMemoryWriter;
use crate::features::hub::provenance_lookup::SqlProvenanceLookup;
use crate::features::hub::reindex_queue::{
    ReindexQueue, ReindexRunner, HUB_REINDEX_MAX_CONCURRENCY, HUB_REINDEX_SHUTDOWN_DRAIN_TIMEOUT,
};
use crate::features::hub::repository::control_store::{self, HubHostSettingsRow};
use crate::features::hub::repository::grant_store::SqlGrantStore;
use crate::features::hub::repository::manifest_repo;
use crate::features::hub::repository::spoke_store::{self, SpokeRole};
use crate::features::hub::review_queue::SqlReviewQueue;
use crate::features::hub::runtime_host::{HubHostController, HubHostRuntimeState};
use crate::features::hub::search_adapter::HubPassageSearch;
use crate::features::hub::source_reader::HubSourceReader;
use crate::interfaces::di::Container;
use async_trait::async_trait;
use axum::Router;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::ipc::ApiError;
use lattice_hub::domain::{InstanceId, Sensitivity};
use lattice_hub::ports::{
    AuditLog, BlobReader, BlobStaging, DocumentManifest, GrantStore, Ingestor, MemoryRecall,
    MemorySyncFeed, MemoryWriter, PassageSearch, ProvenanceLookup, ReviewQueue, SourceReader,
};
use lattice_hub::{Hub, HubSettings, MemoryWritePorts, ReadPorts, SyncPorts, UplinkPorts};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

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
    /// Serves `router` around `hub`, for tests of the server's lifecycle.
    #[cfg(test)]
    pub fn for_tests(
        router: Router,
        hub: Hub,
        staging: FsBlobStaging,
        audit: BatchedAuditLog,
    ) -> Self {
        let shutdown_token = CancellationToken::new();
        let sweep_task = staging.spawn_sweep_loop(shutdown_token.clone());
        Self {
            router,
            hub,
            staging,
            shutdown_token,
            sweep_task,
            reindex: None,
            audit,
        }
    }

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
        content_storage,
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
    let blob_reader: Arc<dyn BlobReader> = Arc::new(CasBlobReader::new(
        database.clone(),
        config.default_vault_sensitivity,
    ));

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

/// The one indexer the app uses for documents that arrive through the Hub, by
/// its own server or by sync, so [`HUB_REINDEX_MAX_CONCURRENCY`] covers both.
///
/// It lasts as long as the app and is not the server's own: restarting the
/// server for a changed setting must not drop documents waiting to be indexed,
/// and quitting must not spend the server's two seconds on indexing before the
/// audit records are saved.
pub fn app_indexer(
    container: &Container,
    controller: &HubHostController,
) -> Arc<dyn AdoptedDocumentIndexer> {
    controller.indexer_or_init(|| {
        Arc::new(ContainerReindexAdapter::new(
            container,
            container.core.background().token().child_token(),
        ))
    })
}

/// Starts (or restarts) the optional in-app Memory Hub HTTP server from persisted
/// `hub_host_settings`. A server that is running already goes on as it was if it
/// cannot move to the saved address.
pub async fn start_in_app_host(
    container: &Container,
    controller: &HubHostController,
) -> Result<HubHostStatusDto> {
    let started = start_with_saved_settings(container, controller).await?;
    apply_later_changes(container, controller, started).await
}

/// Restarts the running server after a change to what it serves or to whom it
/// lets in. If that fails the server is stopped, since it would otherwise go on
/// serving by the settings that were just replaced.
pub async fn restart_in_app_host(
    container: &Container,
    controller: &HubHostController,
) -> Result<HubHostStatusDto> {
    let restarted = restart_or_stop(container, controller).await?;
    apply_later_changes(container, controller, restarted).await
}

/// A server that has just started, and the settings it started with.
type StartedHost = (HubHostRuntimeState, HubHostSettingsRow);

/// Restarts a server whose settings were changed while it was starting. That
/// change found no running server, so nothing else restarts it.
async fn apply_later_changes(
    container: &Container,
    controller: &HubHostController,
    started: StartedHost,
) -> Result<HubHostStatusDto> {
    let (mut runtime, mut serving) = started;
    loop {
        let saved = control_store::load_host_settings(container.database()).await;
        if saved.is_ok_and(|saved| saved.exposes_the_same_as(&serving)) {
            return Ok(compose_host_status(runtime, serving));
        }
        (runtime, serving) = restart_or_stop(container, controller).await?;
    }
}

fn sanitized_restart_reason(err: AppError) -> String {
    let api = ApiError::from(err);
    let Some(detail) = api.details.as_deref().map(str::trim) else {
        return api.message;
    };
    if detail.is_empty() || api.message.contains(detail) {
        return api.message;
    }
    format!("{}: {detail}", api.message)
}

async fn restart_or_stop(
    container: &Container,
    controller: &HubHostController,
) -> Result<StartedHost> {
    match start_with_saved_settings(container, controller).await {
        Ok(started) => Ok(started),
        Err(err) => {
            let reason = sanitized_restart_reason(err);
            let message = format!(
                "Your change is saved, but the server could not restart with it and was \
                 stopped. {reason}"
            );
            controller.stop_after_failure(message.clone()).await;
            Err(AppError::InvalidInput(message))
        }
    }
}

/// Wires `mount_hub` against the live desktop [`Container`] and serves it.
async fn start_with_saved_settings(
    container: &Container,
    controller: &HubHostController,
) -> Result<StartedHost> {
    let connection = spoke_store::load_spoke_settings(container.database()).await?;
    if connection.role == SpokeRole::Spoke {
        return Err(AppError::InvalidInput(
            "This Lattice is connected to a Hub as a Spoke. Switch it to Hub mode to run its \
             own server."
                .into(),
        ));
    }
    let mut settings = control_store::load_host_settings(container.database())
        .await
        .map_err(map_hub_err)?;
    let bind_addr: SocketAddr = settings.bind_addr.parse().map_err(|err| {
        AppError::InvalidInput(format!(
            "Invalid bind address '{}': {err}",
            settings.bind_addr
        ))
    })?;
    let instance_id =
        load_or_create_instance_id(container.core.data_dir()).map_err(AppError::InternalError)?;

    let mut security = OriginHostPolicy::loopback();
    for host in &settings.allow_hosts {
        security = security.with_host(host).map_err(|err| {
            AppError::InvalidInput(format!("Invalid allowed host '{host}': {err}"))
        })?;
    }
    for origin in &settings.allow_origins {
        security = security.with_origin(origin).map_err(|err| {
            AppError::InvalidInput(format!("Invalid allowed origin '{origin}': {err}"))
        })?;
    }

    // Spokes that already synced learn that unfiled documents gained or lost
    // visibility only from this, so a server that cannot record it must not run.
    manifest_repo::sync_default_vault_sensitivity(
        container.database(),
        settings.default_vault_sensitivity,
    )
    .await
    .map_err(map_hub_err)?;

    let handle = mount_hub(
        container,
        HubConfig {
            instance_id,
            default_vault_sensitivity: settings.default_vault_sensitivity,
            security,
            settings: HubSettings::default(),
            staging: None,
            indexer: Some(app_indexer(container, controller)),
        },
    );

    let runtime = controller.start(bind_addr, handle).await?;
    if !settings.enabled {
        control_store::set_host_enabled(container.database(), true)
            .await
            .map_err(map_hub_err)?;
        settings.enabled = true;
    }
    Ok((runtime, settings))
}

/// Loads or creates the persistent [`InstanceId`] stored in `data_dir/.lattice-instance-id`.
/// The app and the headless `lattice-hub` share it.
pub fn load_or_create_instance_id(
    data_dir: &std::path::Path,
) -> std::result::Result<InstanceId, String> {
    use std::io::Write;
    let path = data_dir.join(".lattice-instance-id");
    if path.exists() {
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| format!("failed to read instance id {}: {err}", path.display()))?;
        return InstanceId::new(raw.trim().to_owned())
            .map_err(|err| format!("invalid instance id in {}: {err}", path.display()));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
    }
    let id = lattice_hub::generate_instance_id();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|err| format!("failed to create instance id {}: {err}", path.display()))?;
    writeln!(file, "{}", id.as_str())
        .and_then(|()| file.flush())
        .map_err(|err| format!("failed to write instance id {}: {err}", path.display()))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};

    #[tokio::test]
    async fn stopping_the_apps_server_leaves_its_indexer_running() {
        let tmp = tempfile::tempdir().unwrap();
        let database = DatabaseConnection::new(tmp.path().join("app.db"))
            .await
            .unwrap();
        initialize_database(database.database()).await.unwrap();
        let container = Container::new(
            database.database().clone(),
            None,
            tmp.path().to_path_buf(),
            Arc::default(),
        )
        .await
        .unwrap();
        let controller = HubHostController::new();
        let indexer = app_indexer(&container, &controller);
        let server = mount_hub(
            &container,
            HubConfig {
                indexer: Some(Arc::clone(&indexer)),
                ..HubConfig::default()
            },
        );

        server.shutdown().await;

        let path = std::path::Path::new("saved.txt");
        assert!(indexer.queue_indexing("saved", path, None).await);
        assert!(Arc::ptr_eq(&indexer, &app_indexer(&container, &controller)));
        container.core.background().close();
        container.core.background().wait().await;
        assert!(!indexer.queue_indexing("too-late", path, None).await);
    }

    #[test]
    fn restart_reason_sanitizes_database_errors_and_preserves_invalid_input() {
        let input = sanitized_restart_reason(AppError::InvalidInput(
            "Could not bind Memory Hub to 127.0.0.1:7420: address in use".into(),
        ));
        assert_eq!(
            input,
            "Could not bind Memory Hub to 127.0.0.1:7420: address in use"
        );

        let schema = sanitized_restart_reason(AppError::Database(
            "failed to load hub host settings: no such table: hub_host_settings".into(),
        ));
        assert!(schema.starts_with("Database error"));
        assert!(
            !schema.contains("hub_host_settings"),
            "schema detail leaked: {schema}"
        );

        let busy = sanitized_restart_reason(AppError::DatabaseBusy(
            "failed to begin write tx: database is locked".into(),
        ));
        assert!(busy.starts_with("Database busy"));
    }
}
