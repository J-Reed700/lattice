//! Durable `hub.memory_forward` job handler and enqueue service on `JobRuntime`
//! (design §10: spoke `MemoryForwarding = Off | ProposeToHub`).

use crate::features::hub::repository::spoke_store::{self, MemoryForwarding, SpokeRole};
use crate::features::hub::scope::parse_timestamp;
use crate::features::hub::spoke_client::{SpokeError, SpokeHttpClient};
use crate::features::hub::uplink::SpokeTokenProvider;
use async_trait::async_trait;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobKindRegistration, JobOutcome, JobRuntime, NewJob,
    RecoveryPolicy,
};
use lattice_hub::domain::{
    FactKind, FactScope, InstanceId, OperationId, ProposeRequest, Validity, VaultId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;

/// Durable job kind identifier registered on `JobRuntime`.
pub const HUB_MEMORY_FORWARD_JOB_KIND: &str = "hub.memory_forward";

/// Payload persisted in the `jobs` table for a single `hub.memory_forward` item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryForwardJobPayload {
    pub memory_item_id: String,
}

/// Durable job handler forwarding spoke memories to the hub's `remember` tool.
pub struct HubMemoryForwardJobHandler {
    database: Database,
    instance_id: InstanceId,
    tokens: Arc<dyn SpokeTokenProvider>,
}

impl HubMemoryForwardJobHandler {
    pub fn new(
        database: Database,
        instance_id: InstanceId,
        tokens: Arc<dyn SpokeTokenProvider>,
    ) -> Self {
        Self {
            database,
            instance_id,
            tokens,
        }
    }

    /// Builds the [`JobKindRegistration`] ready to register on [`JobRuntime`].
    pub fn registration(self: Arc<Self>) -> JobKindRegistration {
        JobKindRegistration {
            kind: HUB_MEMORY_FORWARD_JOB_KIND.to_owned(),
            handler: self,
            config: JobKindConfig::new(RecoveryPolicy::Requeue).exclusive_per_subject(),
        }
    }
}

#[async_trait]
impl JobHandler for HubMemoryForwardJobHandler {
    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        if context.is_cancelled() {
            return Ok(JobOutcome::Stopped);
        }

        let payload: MemoryForwardJobPayload =
            serde_json::from_value(context.job().requested.clone()).map_err(|err| {
                AppError::InvalidInput(format!("Invalid hub.memory_forward payload: {err}"))
            })?;

        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        if settings.role != SpokeRole::Spoke
            || settings.memory_forwarding != MemoryForwarding::ProposeToHub
        {
            return Ok(JobOutcome::Failed {
                code: "forwarding_disabled".to_owned(),
                message: "Memory forwarding is not enabled on this instance".to_owned(),
            });
        }
        let Some(hub_url_raw) = settings.hub_url.as_deref() else {
            return Ok(JobOutcome::Failed {
                code: "hub_url_missing".to_owned(),
                message: "No hub URL configured for memory forwarding".to_owned(),
            });
        };
        let hub_url = Url::parse(hub_url_raw)
            .map_err(|err| AppError::InvalidInput(format!("Invalid configured hub URL: {err}")))?;

        let Some(item) =
            spoke_store::load_memory_item_for_forwarding(&self.database, &payload.memory_item_id)
                .await?
        else {
            return Ok(JobOutcome::Failed {
                code: "memory_not_found".to_owned(),
                message: format!("Memory item {} no longer exists", payload.memory_item_id),
            });
        };
        if item.forgotten || item.state != "active" {
            return Ok(JobOutcome::Failed {
                code: "memory_inactive".to_owned(),
                message: "Inactive or forgotten memories are not forwarded to the hub".to_owned(),
            });
        }

        let scope = match item.scope_kind.as_deref() {
            Some("personal") => FactScope::Personal,
            Some("space") => {
                let key = item.scope_key.as_deref().unwrap_or(&item.conv_space_id);
                let mapped = spoke_store::resolve_remote_vault_id(&self.database, key).await?;
                let vault = VaultId::new(mapped)
                    .map_err(|err| AppError::InvalidInput(format!("Invalid vault id: {err}")))?;
                FactScope::Space(vault)
            }
            _ => {
                return Ok(JobOutcome::Failed {
                    code: "scope_not_forwardable".to_owned(),
                    message: "Only personal and space-scoped memories are forwarded to the hub"
                        .to_owned(),
                });
            }
        };

        let kind = FactKind::from_str(&item.kind)
            .map_err(|err| AppError::InvalidInput(format!("Invalid memory kind: {err}")))?;
        let operation_id = deterministic_operation_id(&self.instance_id, &item.id)?;
        let validity = Validity {
            valid_from: item.valid_from.as_deref().and_then(parse_timestamp),
            valid_until: item.valid_until.as_deref().and_then(parse_timestamp),
            verified_at: item.verified_at.as_deref().and_then(parse_timestamp),
        };
        let req = ProposeRequest::new(
            operation_id.clone(),
            item.statement,
            kind,
            scope,
            validity,
            Vec::new(),
        )
        .map_err(|err| AppError::InvalidInput(err.to_string()))?;

        let token = self
            .tokens
            .resolve(settings.credential_ref.as_deref())
            .await?;
        let client = SpokeHttpClient::new(hub_url, token)
            .map_err(|err| AppError::InvalidInput(err.to_string()))?;

        let Some(result) = context.until_cancelled(client.remember(&req)).await else {
            return Ok(JobOutcome::Stopped);
        };

        match result {
            Ok(outcome) => {
                // Propagate persistence errors so `JobRuntime` retries (hub
                // `remember` is idempotent on `operation_id`), ensuring
                // `hub_forwarded_memories` is recorded for pull-sync dedup.
                spoke_store::record_forwarded_memory(
                    &self.database,
                    &item.id,
                    operation_id.as_str(),
                )
                .await?;
                let result_ref = outcome
                    .proposal_id
                    .clone()
                    .or(outcome.memory_id.clone())
                    .unwrap_or_else(|| item.id.clone());
                let message = format!(
                    "Forwarded memory as {} (id={result_ref})",
                    outcome.disposition
                );
                Ok(JobOutcome::Completed {
                    result_ref,
                    message,
                })
            }
            Err(err) => Err(map_spoke_err(err)),
        }
    }
}

fn deterministic_operation_id(
    instance_id: &InstanceId,
    memory_item_id: &str,
) -> Result<OperationId> {
    let raw = format!("spoke:{}:mem:{memory_item_id}", instance_id.as_str());
    if let Ok(op) = OperationId::new(raw.clone()) {
        return Ok(op);
    }
    let digest = hex::encode(Sha256::digest(raw.as_bytes()));
    OperationId::new(format!("spoke-mem:{digest}"))
        .map_err(|err| AppError::InternalError(format!("Failed to build operation id: {err}")))
}

fn map_spoke_err(err: SpokeError) -> AppError {
    if err.is_transient() {
        AppError::ServiceNotAvailable(err.to_string())
    } else {
        AppError::Other(err.to_string())
    }
}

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
        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        if settings.role != SpokeRole::Spoke
            || settings.memory_forwarding != MemoryForwarding::ProposeToHub
            || settings.hub_url.is_none()
        {
            return Ok(None);
        }
        let job_id = self.enqueue(memory_item_id).await?;
        Ok(Some(job_id))
    }

    /// Explicitly enqueues a `hub.memory_forward` job for `memory_item_id`.
    pub async fn enqueue(&self, memory_item_id: &str) -> Result<String> {
        let payload = MemoryForwardJobPayload {
            memory_item_id: memory_item_id.to_owned(),
        };
        let requested = serde_json::to_value(&payload).map_err(|err| {
            AppError::InternalError(format!("Failed to encode memory forward job: {err}"))
        })?;
        let payload_hash = hex::encode(Sha256::digest(requested.to_string().as_bytes()));
        let operation_id = format!("hub.memory_forward:{memory_item_id}");
        let record = self
            .jobs
            .submit(&NewJob {
                kind: HUB_MEMORY_FORWARD_JOB_KIND.to_owned(),
                subject_id: Some(memory_item_id.to_owned()),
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
