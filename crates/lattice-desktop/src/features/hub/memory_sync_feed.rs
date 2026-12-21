//! SQLite adapter implementing [`lattice_hub::ports::MemorySyncFeed`] for
//! tombstone-capable Hub → Spoke memory synchronization.

use crate::features::hub::repository::memory_sync_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{ClientId, HubResult, MemorySyncPage, MemorySyncQuery};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::MemorySyncFeed;

/// Database-backed [`MemorySyncFeed`] enforcing full vault/sensitivity/personal
/// scope rules plus `conversation_memory_state` readiness checks.
pub struct SqlMemorySyncFeed {
    database: Database,
}

impl SqlMemorySyncFeed {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

#[async_trait]
impl MemorySyncFeed for SqlMemorySyncFeed {
    async fn list_memory_sync(
        &self,
        query: &MemorySyncQuery,
        scope: &EffectiveScope,
        caller: &ClientId,
    ) -> HubResult<MemorySyncPage> {
        memory_sync_repo::list_memory_sync_entries(&self.database, query, scope, caller).await
    }
}
