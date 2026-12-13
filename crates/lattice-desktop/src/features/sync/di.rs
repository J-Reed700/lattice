//! Dependency injection wiring for the E2EE sync feature.

use std::sync::Arc;

use lattice_core::application::ports::CredentialsPort;
use lattice_core::shared::persistence::Database;

use crate::features::sync::crypto::AeadSyncCrypto;
use crate::features::sync::repository::SqliteSyncStateStore;
use crate::features::sync::service::SyncService;
use crate::features::sync::transport::HttpSyncTransport;
use crate::interfaces::di::Container;

#[derive(Clone)]
pub struct SyncDi {
    pub sync_service: Arc<SyncService>,
}

pub fn build(database: Database, credentials: Arc<dyn CredentialsPort>) -> SyncDi {
    let crypto = Arc::new(AeadSyncCrypto::default());
    let transport = Arc::new(HttpSyncTransport::new());
    let store = Arc::new(SqliteSyncStateStore::new(database));
    let sync_service = Arc::new(SyncService::new(crypto, transport, store, credentials));
    SyncDi { sync_service }
}

/// Sync's registrar surface on `Container`.
impl Container {
    pub fn sync_service(&self) -> Arc<SyncService> {
        Arc::clone(self.system.sync_service())
    }
}
