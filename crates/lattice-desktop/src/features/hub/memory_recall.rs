//! Hub `MemoryRecall` adapter over `conversation_memory_items`.

use crate::features::hub::repository::memory_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{HubResult, InstanceId, ListPage, MemoryFact, MemoryId, RecallQuery};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::MemoryRecall;

/// Recalls scoped memory facts with deterministic `(created_at, id)` keyset
/// pagination and scope-safe single-item lookup.
pub struct HubMemoryRecall {
    database: Database,
    instance_id: InstanceId,
}

impl HubMemoryRecall {
    pub fn new(database: Database, instance_id: InstanceId) -> Self {
        Self {
            database,
            instance_id,
        }
    }
}

#[async_trait]
impl MemoryRecall for HubMemoryRecall {
    async fn recall(
        &self,
        q: &RecallQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>> {
        memory_repo::recall_memories(&self.database, q, scope, &self.instance_id).await
    }

    async fn get_by_id(
        &self,
        id: &MemoryId,
        scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>> {
        memory_repo::get_memory_by_id(&self.database, id, scope, &self.instance_id).await
    }
}
