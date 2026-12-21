//! Hub `DocumentManifest` adapter backed by SQLite.

use crate::features::hub::repository::manifest_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    HubResult, InstanceId, ListPage, ManifestEntry, ManifestQuery, Sensitivity,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::DocumentManifest;

/// Paginates readable non-chat documents with granted-only `VaultSummary` projections.
pub struct SqlDocumentManifest {
    database: Database,
    default_sensitivity: Sensitivity,
    instance_id: InstanceId,
}

impl SqlDocumentManifest {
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
impl DocumentManifest for SqlDocumentManifest {
    async fn list_documents(
        &self,
        query: &ManifestQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<ManifestEntry>> {
        manifest_repo::list_manifest_page(
            &self.database,
            query,
            scope,
            self.default_sensitivity,
            &self.instance_id,
        )
        .await
    }
}
