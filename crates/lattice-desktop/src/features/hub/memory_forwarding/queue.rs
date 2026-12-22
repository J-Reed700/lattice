//! Queues what happens to a memory here for the Hub to hear about.

use super::{MemoryForwardAction, MemoryForwardJobPayload, HUB_MEMORY_FORWARD_JOB_KIND};
use crate::features::hub::repository::spoke_store::{self, MemoryForwarding, SpokeRole};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, NewJob};
use lattice_hub::domain::RevisionAction;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

/// Helper for enqueueing `hub.memory_forward` jobs onto `JobRuntime`.
#[derive(Clone)]
pub struct HubMemoryForwardingService {
    database: Database,
    jobs: Arc<JobRuntime>,
}

impl HubMemoryForwardingService {
    pub fn new(database: Database, jobs: Arc<JobRuntime>) -> Self {
        Self { database, jobs }
    }

    /// Enqueues `hub.memory_forward` only when running in `spoke` mode with
    /// `MemoryForwarding::ProposeToHub` and a configured hub URL.
    pub async fn enqueue_if_configured(&self, memory_item_id: &str) -> Result<Option<String>> {
        if !self.is_configured().await? {
            return Ok(None);
        }
        let job_id = self.enqueue(memory_item_id).await?;
        Ok(Some(job_id))
    }

    /// Enqueues a `hub.memory_forward` `Revise` job only when running in `spoke`
    /// mode with `MemoryForwarding::ProposeToHub` and a configured hub URL.
    pub async fn enqueue_revise_if_configured(
        &self,
        memory_item_id: &str,
        target_remote_memory_id: &str,
        revision: RevisionAction,
    ) -> Result<Option<String>> {
        if !self.is_configured().await? {
            return Ok(None);
        }
        let job_id = self
            .enqueue_revise(memory_item_id, target_remote_memory_id, revision)
            .await?;
        Ok(Some(job_id))
    }

    /// Enqueues a `hub.memory_forward` `RevisePending` job only when running in
    /// `spoke` mode with `MemoryForwarding::ProposeToHub` and a configured hub URL.
    pub async fn enqueue_revise_pending_if_configured(
        &self,
        memory_item_id: &str,
        target_local_memory_id: &str,
        proposal_id: &str,
        revision: RevisionAction,
    ) -> Result<Option<String>> {
        if !self.is_configured().await? {
            return Ok(None);
        }
        let job_id = self
            .enqueue_revise_pending(
                memory_item_id,
                target_local_memory_id,
                proposal_id,
                revision,
            )
            .await?;
        Ok(Some(job_id))
    }

    /// Explicitly enqueues a `hub.memory_forward` `RevisePending` job.
    pub async fn enqueue_revise_pending(
        &self,
        memory_item_id: &str,
        target_local_memory_id: &str,
        proposal_id: &str,
        revision: RevisionAction,
    ) -> Result<String> {
        let (action_tag, nonce) = match &revision {
            RevisionAction::Correct { .. } => ("correct", memory_item_id.to_owned()),
            RevisionAction::Forget => ("forget", Uuid::new_v4().to_string()),
            RevisionAction::Verify => ("verify", Uuid::new_v4().to_string()),
        };
        let payload = MemoryForwardJobPayload {
            memory_item_id: memory_item_id.to_owned(),
            action: MemoryForwardAction::RevisePending {
                target_local_memory_id: target_local_memory_id.to_owned(),
                proposal_id: proposal_id.to_owned(),
                revision,
            },
            revision_nonce: Some(nonce.clone()),
            hub_url: None,
        };
        let payload_hash = hex::encode(Sha256::digest(
            serde_json::to_string(&payload)
                .map_err(|err| {
                    AppError::InternalError(format!(
                        "Failed to encode pending memory revise job: {err}"
                    ))
                })?
                .as_bytes(),
        ));
        let short_hash = payload_hash.get(..16).unwrap_or(payload_hash.as_str());
        let operation_id = format!(
            "hub.memory_revise_pending:{target_local_memory_id}:{action_tag}:{nonce}:{short_hash}"
        );
        self.submit_payload(memory_item_id, &operation_id, payload)
            .await
    }

    /// Explicitly enqueues a `hub.memory_forward` `Remember` job for `memory_item_id`.
    pub async fn enqueue(&self, memory_item_id: &str) -> Result<String> {
        let payload = MemoryForwardJobPayload {
            memory_item_id: memory_item_id.to_owned(),
            action: MemoryForwardAction::Remember,
            revision_nonce: None,
            hub_url: None,
        };
        let operation_id = format!("hub.memory_forward:{memory_item_id}");
        self.submit_payload(memory_item_id, &operation_id, payload)
            .await
    }

    /// Explicitly enqueues a `hub.memory_forward` `Revise` job for `memory_item_id`.
    pub async fn enqueue_revise(
        &self,
        memory_item_id: &str,
        target_remote_memory_id: &str,
        revision: RevisionAction,
    ) -> Result<String> {
        let (action_tag, nonce) = match &revision {
            RevisionAction::Correct { .. } => ("correct", memory_item_id.to_owned()),
            RevisionAction::Forget => ("forget", Uuid::new_v4().to_string()),
            RevisionAction::Verify => ("verify", Uuid::new_v4().to_string()),
        };
        let payload = MemoryForwardJobPayload {
            memory_item_id: memory_item_id.to_owned(),
            action: MemoryForwardAction::Revise {
                target_remote_memory_id: target_remote_memory_id.to_owned(),
                revision,
            },
            revision_nonce: Some(nonce.clone()),
            hub_url: None,
        };
        let payload_hash = hex::encode(Sha256::digest(
            serde_json::to_string(&payload)
                .map_err(|err| {
                    AppError::InternalError(format!("Failed to encode memory revise job: {err}"))
                })?
                .as_bytes(),
        ));
        let short_hash = payload_hash.get(..16).unwrap_or(payload_hash.as_str());
        let operation_id =
            format!("hub.memory_revise:{memory_item_id}:{action_tag}:{nonce}:{short_hash}");
        self.submit_payload(memory_item_id, &operation_id, payload)
            .await
    }

    async fn is_configured(&self) -> Result<bool> {
        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        Ok(settings.role == SpokeRole::Spoke
            && settings.memory_forwarding == MemoryForwarding::ProposeToHub
            && settings.hub_url.is_some())
    }

    async fn submit_payload(
        &self,
        subject_id: &str,
        operation_id: &str,
        mut payload: MemoryForwardJobPayload,
    ) -> Result<String> {
        if payload.hub_url.is_none() {
            payload.hub_url = spoke_store::load_spoke_settings(&self.database)
                .await?
                .hub_url;
        }
        // The Hub is part of the id: told to another one, it is another job.
        let operation_id = match payload.hub_url.as_deref() {
            Some(hub_url) => format!("{operation_id}@{hub_url}"),
            None => operation_id.to_owned(),
        };
        let requested = serde_json::to_value(&payload).map_err(|err| {
            AppError::InternalError(format!("Failed to encode memory forward job: {err}"))
        })?;
        let payload_hash = hex::encode(Sha256::digest(requested.to_string().as_bytes()));
        let record = self
            .jobs
            .submit(&NewJob {
                kind: HUB_MEMORY_FORWARD_JOB_KIND.to_owned(),
                subject_id: Some(subject_id.to_owned()),
                operation_id,
                payload_hash,
                requested,
                progress_total: 1,
                message: "Queued for memory proposal forwarding to hub".to_owned(),
            })
            .await?;
        Ok(record.id)
    }
}
