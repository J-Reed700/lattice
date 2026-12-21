//! `HubSpokeTriggerPort` implementation bridging `features::conversation`
//! document-space assignments and memory commits/revisions onto `JobRuntime`
//! durable jobs without introducing a cross-feature dependency into `features::hub`.

use crate::features::hub::memory_forwarding::HubMemoryForwardingService;
use crate::features::hub::repository::spoke_store;
use crate::features::hub::uplink::HubUplinkService;
use async_trait::async_trait;
use lattice_core::application::ports::{HubSpokeTriggerPort, MemoryRevisionForwardKind};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_hub::domain::RevisionAction;
use std::sync::Arc;

/// Enqueues durable `hub.uplink` and `hub.memory_forward` jobs when this
/// installation is configured as a spoke.
pub struct JobRuntimeSpokeTrigger {
    database: Database,
    uplink: HubUplinkService,
    memory_forwarding: HubMemoryForwardingService,
}

impl JobRuntimeSpokeTrigger {
    pub fn new(database: Database, jobs: Arc<JobRuntime>) -> Self {
        Self {
            database: database.clone(),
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

    async fn on_memory_revised(
        &self,
        target_memory_id: &str,
        kind: MemoryRevisionForwardKind,
        replacement_memory_id: Option<&str>,
        replacement_text: Option<&str>,
    ) {
        let target =
            match spoke_store::lookup_forwarded_target(&self.database, target_memory_id).await {
                Ok(target) => target,
                Err(err) => {
                    tracing::warn!(
                        target_memory_id = %target_memory_id,
                        error = %err,
                        "Failed to look up remote hub target for revision forwarding"
                    );
                    return;
                }
            };

        match target {
            Some(spoke_store::ForwardedTarget::RemoteMemory(remote_id)) => {
                let (subject_id, revision) = match kind {
                    MemoryRevisionForwardKind::Correct => {
                        let Some(text) = replacement_text.map(str::trim).filter(|s| !s.is_empty())
                        else {
                            return;
                        };
                        (
                            replacement_memory_id.unwrap_or(target_memory_id),
                            RevisionAction::Correct {
                                statement: text.to_owned(),
                            },
                        )
                    }
                    MemoryRevisionForwardKind::Forget => (target_memory_id, RevisionAction::Forget),
                    MemoryRevisionForwardKind::Verify => (target_memory_id, RevisionAction::Verify),
                };
                if let Err(err) = self
                    .memory_forwarding
                    .enqueue_revise_if_configured(subject_id, &remote_id, revision)
                    .await
                {
                    tracing::warn!(
                        target_memory_id = %target_memory_id,
                        remote_id = %remote_id,
                        error = %err,
                        "Failed to enqueue automatic hub.memory_forward revise job"
                    );
                }
            }
            Some(spoke_store::ForwardedTarget::PendingProposal(proposal_id)) => {
                let (subject_id, revision) = match kind {
                    MemoryRevisionForwardKind::Forget => (target_memory_id, RevisionAction::Forget),
                    MemoryRevisionForwardKind::Correct => {
                        let Some(text) = replacement_text.map(str::trim).filter(|s| !s.is_empty())
                        else {
                            return;
                        };
                        (
                            replacement_memory_id.unwrap_or(target_memory_id),
                            RevisionAction::Correct {
                                statement: text.to_owned(),
                            },
                        )
                    }
                    MemoryRevisionForwardKind::Verify => {
                        // Nothing accepted on the hub ledger to verify yet.
                        return;
                    }
                };
                if let Err(err) = self
                    .memory_forwarding
                    .enqueue_revise_pending_if_configured(
                        subject_id,
                        target_memory_id,
                        &proposal_id,
                        revision,
                    )
                    .await
                {
                    tracing::warn!(
                        target_memory_id = %target_memory_id,
                        proposal_id = %proposal_id,
                        error = %err,
                        "Failed to enqueue automatic hub.memory_forward pending revision job"
                    );
                }
            }
            None => {
                // Unlinked local correction falls back to forwarding the new item as `remember`.
                if kind == MemoryRevisionForwardKind::Correct {
                    if let Some(new_id) = replacement_memory_id {
                        self.on_memory_committed(new_id).await;
                    }
                }
            }
        }
    }
}
