//! Hub `MemoryWriter` adapter applying auto-accepted space-scoped facts.

use crate::features::hub::repository::{ledger_apply, proposal_store};
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    AcceptedChange, ClientId, HubResult, InstanceId, MemoryFact, OperationId,
};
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

    async fn lookup_by_operation(
        &self,
        client: &ClientId,
        operation_id: &OperationId,
    ) -> HubResult<Option<MemoryFact>> {
        ledger_apply::lookup_applied_memory_by_operation(
            &self.database,
            client,
            operation_id,
            &self.instance_id,
        )
        .await
    }
}
