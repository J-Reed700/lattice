//! Hub `ProvenanceLookup` adapter backed by `documents` + `document_provenance`.

use crate::features::hub::repository::provenance_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{EvidenceRef, HubResult, Sensitivity, Trust};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::ProvenanceLookup;

/// Resolves evidence trust server-side strictly under the caller's read scope.
pub struct SqlProvenanceLookup {
    database: Database,
    default_sensitivity: Sensitivity,
}

impl SqlProvenanceLookup {
    pub fn new(database: Database, default_sensitivity: Sensitivity) -> Self {
        Self {
            database,
            default_sensitivity,
        }
    }
}

#[async_trait]
impl ProvenanceLookup for SqlProvenanceLookup {
    async fn trust_of(&self, evidence: &[EvidenceRef], scope: &EffectiveScope) -> HubResult<Trust> {
        provenance_repo::resolve_evidence_trust(
            &self.database,
            evidence,
            scope,
            self.default_sensitivity,
        )
        .await
    }
}
