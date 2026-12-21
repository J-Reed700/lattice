//! Hub `SourceReader` adapter backed by scoped chunk-index keyset pagination.

use crate::features::hub::repository::source_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    Cursor, HubResult, InstanceId, ListPage, Sensitivity, SourceRef, SourceText,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::SourceReader;

/// Reads document chunks under `EffectiveScope`, always returning
/// `HubError::NotFound` for out-of-scope or missing IDs.
pub struct HubSourceReader {
    database: Database,
    default_sensitivity: Sensitivity,
    instance_id: InstanceId,
}

impl HubSourceReader {
    pub fn new(
        database: Database,
        default_sensitivity: Sensitivity,
        instance_id: InstanceId,
    ) -> Self {
        Self {
            database,
            default_sensitivity,
            instance_id,
        }
    }
}

#[async_trait]
impl SourceReader for HubSourceReader {
    async fn read(
        &self,
        at: &SourceRef,
        cursor: Option<&Cursor>,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<SourceText>> {
        source_repo::read_source_page(
            &self.database,
            at,
            cursor,
            scope,
            self.default_sensitivity,
            &self.instance_id,
        )
        .await
    }
}
