//! Memory Hub dependency wiring and mount entry point.
//!
//! This is the only file in `features::hub` that names `interfaces::di::Container`
//! and adds the single `Container::hub()` accessor (design §12).

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::repository::grant_store::SqlGrantStore;
use crate::features::hub::search_adapter::HubPassageSearch;
use crate::features::hub::source_reader::HubSourceReader;
use crate::interfaces::di::Container;
use async_trait::async_trait;
use axum::Router;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::Result;
use lattice_hub::domain::{InstanceId, Sensitivity};
use lattice_hub::ports::{AuditLog, GrantStore, MemoryRecall, PassageSearch, SourceReader};
use lattice_hub::{Hub, HubSettings};
use lattice_mcp::{Authenticator, BearerTokens, OriginHostPolicy};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Configuration for mounting the Memory Hub HTTP router.
#[derive(Debug, Clone)]
pub struct HubConfig {
    /// Stable identity of this Lattice instance stamped into fallback provenance.
    pub instance_id: InstanceId,
    /// Sensitivity applied to unfiled documents (zero space memberships).
    pub default_vault_sensitivity: Sensitivity,
    /// `Host` and `Origin` allowlist policy guarding `/mcp`.
    pub security: OriginHostPolicy,
    /// Timeout and runtime settings passed to [`Hub`].
    pub settings: HubSettings,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            instance_id: InstanceId::generate(),
            default_vault_sensitivity: Sensitivity::Personal,
            security: OriginHostPolicy::loopback(),
            settings: HubSettings::default(),
        }
    }
}

/// Mounted hub HTTP router plus lifecycle handles for graceful shutdown.
pub struct HubHandle {
    /// `axum::Router` serving stateless Streamable HTTP `/mcp` and `/health`.
    pub router: Router,
    /// Core `Hub` façade (useful for in-process callers/tests).
    pub hub: Hub,
    /// Cancellation token callers can signal on shutdown.
    pub shutdown_token: CancellationToken,
    audit: BatchedAuditLog,
}

impl HubHandle {
    /// Triggers cancellation and drains all queued audit records to SQLite.
    pub async fn shutdown(self) {
        self.shutdown_token.cancel();
        self.audit.shutdown().await;
    }
}

/// Mounts the Memory Hub over `container`'s existing database, vector index,
/// embedder, and `HybridSearchFactory`.
pub fn mount_hub(container: &Container, config: HubConfig) -> HubHandle {
    let database = container.database().clone();
    let vector_search = Arc::clone(container.search.vector_search());
    let hybrid_factory = container.search.hybrid_search_factory();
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
    let recall: Arc<dyn MemoryRecall> =
        Arc::new(HubMemoryRecall::new(database.clone(), config.instance_id));

    let audit_writer = BatchedAuditLog::start(database.clone());
    let audit: Arc<dyn AuditLog> = Arc::new(audit_writer.clone());
    let hub = Hub::new(search, reader, recall, audit, config.settings);

    let grant_store: Arc<dyn GrantStore> = Arc::new(SqlGrantStore::new(database));
    let authenticator: Arc<dyn Authenticator> = Arc::new(BearerTokens::new(grant_store));
    let router = lattice_mcp::router(hub.clone(), authenticator, config.security);

    HubHandle {
        router,
        hub,
        shutdown_token: CancellationToken::new(),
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
