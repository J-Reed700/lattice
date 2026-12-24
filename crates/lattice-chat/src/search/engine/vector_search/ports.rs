//! Ports decoupling vector index lifecycle from desktop embedding-generation
//! preparation and SQLite restore queries.

use async_trait::async_trait;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;

/// One keyset-paginated page of persisted embeddings restored from SQLite.
pub struct VectorRestorePage {
    pub entries: Vec<(String, Vec<f32>, String, String, String)>,
    pub cursor: String,
}

/// Port implemented by the desktop composition root to prepare and stream
/// persisted embedding generations when binding or hot-rebinding a model.
#[async_trait]
pub trait EmbeddingGenerationStore: Send + Sync {
    async fn prepare(&self, database: &Database, model: &dyn EmbeddingPort) -> Result<usize>;

    async fn restore_page(
        &self,
        database: &Database,
        identity: &str,
        dimension: usize,
        cursor: &str,
        limit: i64,
    ) -> Result<VectorRestorePage>;
}
