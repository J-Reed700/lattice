//! `HubSpokeTriggerPort` implementation bridging `features::conversation`
//! document-space assignments and memory commits onto `JobRuntime` durable jobs
//! without introducing a cross-feature dependency into `features::hub`.

use crate::features::hub::memory_forwarding::HubMemoryForwardingService;
use crate::features::hub::uplink::HubUplinkService;
use async_trait::async_trait;
use lattice_core::application::ports::HubSpokeTriggerPort;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use std::sync::Arc;

/// Enqueues durable `hub.uplink` and `hub.memory_forward` jobs when this
/// installation is configured as a spoke.
pub struct JobRuntimeSpokeTrigger {
    uplink: HubUplinkService,
    memory_forwarding: HubMemoryForwardingService,
}

impl JobRuntimeSpokeTrigger {
    pub fn new(database: Database, jobs: Arc<JobRuntime>) -> Self {
        Self {
            uplink: HubUplinkService::new(database.clone(), Arc::clone(&jobs)),
            memory_forwarding: HubMemoryForwardingService::new(database, jobs),
        }
    }
}

#[async_trait]
impl HubSpokeTriggerPort for JobRuntimeSpokeTrigger {
    async fn on_documents_assigned_to_space(&self, space_id: &str, document_ids: &[String]) {
        let space_ids = [space_id.to_owned()];
        for document_id in document_ids {
            if let Err(err) = self
                .uplink
                .enqueue_document_if_configured(document_id, &space_ids)
                .await
            {
                tracing::warn!(
                    document_id = %document_id,
                    space_id = %space_id,
                    error = %err,
                    "Failed to enqueue automatic hub.uplink job"
                );
            }
        }
    }

    async fn on_memory_committed(&self, memory_item_id: &str) {
        if let Err(err) = self
            .memory_forwarding
            .enqueue_if_configured(memory_item_id)
            .await
        {
            tracing::warn!(
                memory_item_id = %memory_item_id,
                error = %err,
                "Failed to enqueue automatic hub.memory_forward job"
            );
        }
    }
}
