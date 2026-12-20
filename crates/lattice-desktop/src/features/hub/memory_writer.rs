//! Hub `MemoryWriter` adapter applying auto-accepted space-scoped facts.

use crate::features::hub::repository::proposal_store;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{AcceptedChange, HubResult, InstanceId, MemoryFact};
use lattice_hub::ports::MemoryWriter;

/// Commits auto-accepted space-scoped memory additions through the shared
/// typed `KnowledgeCommand` ledger helper.
pub struct SqlMemoryWriter {
    database: Database,
    instance_id: InstanceId,
}

impl SqlMemoryWriter {
    pub fn new(database: Database, instance_id: InstanceId) -> Self {
        Self {
            database,
            instance_id,
        }
    }
}

#[async_trait]
impl MemoryWriter for SqlMemoryWriter {
    async fn apply(&self, change: AcceptedChange) -> HubResult<MemoryFact> {
        proposal_store::apply_accepted_change(&self.database, &change, &self.instance_id).await
    }
}
