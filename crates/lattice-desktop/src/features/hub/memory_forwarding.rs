//! Durable `hub.memory_forward` job handler and enqueue service on `JobRuntime`
//! (design §10: spoke `MemoryForwarding = Off | ProposeToHub`).

use crate::features::hub::repository::spoke_store::{
    self, MemoryForwardRow, MemoryForwarding, SpokeRole,
};
use crate::features::hub::scope::parse_timestamp;
use crate::features::hub::spoke_client::{is_same_hub, SpokeError, SpokeHttpClient};
use crate::features::hub::uplink::SpokeTokenProvider;
use async_trait::async_trait;
use lattice_core::domain::conversation::memory::{effective_shareable_scope, ShareableMemoryScope};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobKindRegistration, JobOutcome, JobRuntime, NewJob,
    RecoveryPolicy,
};
use lattice_hub::domain::{
    FactKind, FactScope, InstanceId, MemoryId, OperationId, ProposeRequest, ReviseRequest,
    RevisionAction, Validity, VaultId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;

/// Durable job kind identifier registered on `JobRuntime`.
pub const HUB_MEMORY_FORWARD_JOB_KIND: &str = "hub.memory_forward";

/// Action carried by a `hub.memory_forward` job payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryForwardAction {
    /// Forward a newly committed local memory via `tools/call` `remember`.
    #[default]
    Remember,
    /// Forward a correction, forget, or verification on a linked hub memory via
    /// `tools/call` `revise`.
    Revise {
        target_remote_memory_id: String,
        revision: RevisionAction,
    },
    /// Withdraw a still-pending hub proposal (forgetting or replacing it) or,
    /// if the hub owner accepted it in the meantime, immediately follow up with
    /// `tools/call` `revise` against the resulting hub memory ID.
    RevisePending {
        target_local_memory_id: String,
        proposal_id: String,
        revision: RevisionAction,
    },
}

/// Payload persisted in the `jobs` table for a single `hub.memory_forward` item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryForwardJobPayload {
    pub memory_item_id: String,
    #[serde(default)]
    pub action: MemoryForwardAction,
    /// Per-event idempotency nonce captured at enqueue time so job retries stay
    /// idempotent while repeated `Verify`/`Forget` edits queue fresh hub proposals.
    #[serde(default)]
    pub revision_nonce: Option<String>,
    /// Hub address configured when this forward was queued, so switching to
    /// another Hub never leaks queued memories or revisions to the wrong server.
    #[serde(default)]
    pub hub_url: Option<String>,
}

/// Durable job handler forwarding spoke memories to the hub's `remember` and
/// `revise` tools.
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

    async fn run_remember(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
    ) -> Result<JobOutcome> {
        let Some(item) =
            spoke_store::load_memory_item_for_forwarding(&self.database, memory_item_id).await?
        else {
            return Ok(JobOutcome::Failed {
                code: "memory_not_found".to_owned(),
                message: format!("Memory item {memory_item_id} no longer exists"),
            });
        };
        if item.forgotten || item.state != "active" {
            // If this item was ALREADY forwarded to the hub before a transient
            // retry (e.g., forgotten while the initial `remember` was in flight
            // and the follow-up withdrawal failed transiently), complete the
            // pending withdrawal / revise-forget instead of abandoning it!
            if let Some(target) =
                spoke_store::lookup_forwarded_target(&self.database, &item.id).await?
            {
                return match target {
                    spoke_store::ForwardedTarget::PendingProposal(proposal_id) => {
                        Box::pin(self.run_revise_pending(
                            context,
                            client,
                            &item.id,
                            item.id.clone(),
                            proposal_id,
                            RevisionAction::Forget,
                            None,
                        ))
                        .await
                    }
                    spoke_store::ForwardedTarget::RemoteMemory(remote_id) => {
                        self.run_revise(
                            context,
                            client,
                            &item.id,
                            remote_id,
                            RevisionAction::Forget,
                            None,
                        )
                        .await
                    }
                };
            }
            return Ok(JobOutcome::Failed {
                code: "memory_inactive".to_owned(),
                message: "Inactive or forgotten memories are not forwarded to the hub".to_owned(),
            });
        }

        if item.is_restricted {
            return Ok(kept_on_this_device(item.id));
        }

        let scope = match shareable_scope(&item) {
            Some(ShareableMemoryScope::Personal) => FactScope::Personal,
            Some(ShareableMemoryScope::Space(local_space_id)) => {
                let mapped =
                    spoke_store::resolve_remote_vault_id(&self.database, local_space_id).await?;
                let vault = VaultId::new(mapped)
                    .map_err(|err| AppError::InvalidInput(format!("Invalid vault id: {err}")))?;
                FactScope::Space(vault)
            }
            None => return Ok(private_to_this_device(item.id)),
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

        let Some(result) = context.until_cancelled(client.remember(&req)).await else {
            return Ok(JobOutcome::Stopped);
        };

        match result {
            Ok(outcome) => {
                // Propagate persistence errors so `JobRuntime` retries (hub
                // `remember` is idempotent on `operation_id`), ensuring
                // `hub_forwarded_memories` is recorded for pull-sync dedup,
                // pending-proposal withdrawal, and subsequent `revise` forwarding.
                spoke_store::record_forwarded_memory(
                    &self.database,
                    &item.id,
                    operation_id.as_str(),
                    outcome.proposal_id.as_deref(),
                    outcome.memory_id.as_deref(),
                )
                .await?;

                // Close the in-flight race: if the local memory was forgotten
                // or superseded while `remember` was over the wire, immediately
                // withdraw the pending proposal (or revise-forget the applied
                // hub fact) so it never leaks to other spokes.
                let still_active =
                    spoke_store::load_memory_item_for_forwarding(&self.database, &item.id)
                        .await?
                        .is_some_and(|fresh| !fresh.forgotten && fresh.state == "active");
                if !still_active {
                    if let Some(remote_id) = outcome.memory_id.clone() {
                        return self
                            .run_revise(
                                context,
                                client,
                                &item.id,
                                remote_id,
                                RevisionAction::Forget,
                                None,
                            )
                            .await;
                    }
                    if let Some(proposal_id) = outcome.proposal_id.clone() {
                        return Box::pin(self.run_revise_pending(
                            context,
                            client,
                            &item.id,
                            item.id.clone(),
                            proposal_id,
                            RevisionAction::Forget,
                            None,
                        ))
                        .await;
                    }
                }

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

    async fn run_revise(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
        target_remote_memory_id: String,
        revision: RevisionAction,
        revision_nonce: Option<&str>,
    ) -> Result<JobOutcome> {
        let is_correct = matches!(revision, RevisionAction::Correct { .. });
        let local =
            spoke_store::load_memory_item_for_forwarding(&self.database, memory_item_id).await?;
        match (&revision, local) {
            // Only a correction carries text; a forget or a check of a memory the
            // Hub already has gives nothing away.
            (RevisionAction::Correct { .. }, Some(item)) if item.is_restricted => {
                return Ok(kept_on_this_device(item.id));
            }
            // The Hub has the earlier text, from before the memory was narrowed
            // to its chat, folder or course.
            (RevisionAction::Correct { .. }, Some(item)) if shareable_scope(&item).is_none() => {
                return Ok(private_to_this_device(item.id));
            }
            (RevisionAction::Forget, Some(item)) if is_in_use(&item) => {
                return Ok(restored_here(item.id));
            }
            (RevisionAction::Forget, Some(item)) => {
                // Before sending, so a sync that sees the Hub's answer first
                // already knows who asked.
                spoke_store::record_forget_requested_here(
                    &self.database,
                    &item.id,
                    &target_remote_memory_id,
                )
                .await?;
            }
            _ => {}
        }
        let operation_id = deterministic_revise_operation_id(
            &self.instance_id,
            memory_item_id,
            &revision,
            revision_nonce,
        )?;
        let target = MemoryId::new(target_remote_memory_id)
            .map_err(|err| AppError::InvalidInput(format!("Invalid target memory id: {err}")))?;
        let req = ReviseRequest::new(operation_id.clone(), target, revision, None, Vec::new())
            .map_err(|err| AppError::InvalidInput(err.to_string()))?;

        let Some(result) = context.until_cancelled(client.revise(&req)).await else {
            return Ok(JobOutcome::Stopped);
        };

        match result {
            Ok(outcome) => {
                // Only record `hub_forwarded_memories` for `Correct` (where
                // `memory_item_id` is the new replacement item) so accepting
                // the correction on the hub correlates back without duplicating.
                // Never overwrite the original `operation_id` on `Verify` or `Forget`.
                if is_correct {
                    spoke_store::record_forwarded_memory(
                        &self.database,
                        memory_item_id,
                        operation_id.as_str(),
                        outcome.proposal_id.as_deref(),
                        outcome.memory_id.as_deref(),
                    )
                    .await?;
                }
                let result_ref = outcome
                    .proposal_id
                    .clone()
                    .or(outcome.memory_id.clone())
                    .unwrap_or_else(|| memory_item_id.to_owned());
                let message = format!(
                    "Forwarded memory revision as {} (id={result_ref})",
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

    #[allow(clippy::too_many_arguments)]
    async fn run_revise_pending(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
        target_local_memory_id: String,
        proposal_id: String,
        revision: RevisionAction,
        revision_nonce: Option<&str>,
    ) -> Result<JobOutcome> {
        if matches!(revision, RevisionAction::Forget) {
            let local =
                spoke_store::load_memory_item_for_forwarding(&self.database, memory_item_id)
                    .await?;
            if let Some(item) = local.filter(is_in_use) {
                return Ok(restored_here(item.id));
            }
        }
        let Some(result) = context
            .until_cancelled(client.withdraw_proposal(&proposal_id))
            .await
        else {
            return Ok(JobOutcome::Stopped);
        };

        let outcome = match result {
            Ok(outcome) => outcome,
            Err(SpokeError::NotFound(_)) => {
                // Hub explicitly confirmed the proposal no longer exists
                // (`{"code":"not_found"}`); an older hub lacking the route
                // returns `SpokeError::HttpStatus { status: 404 }` and fails
                // cleanly instead of silently dropping the revision.
                if matches!(revision, RevisionAction::Correct { .. }) {
                    return self.run_remember(context, client, memory_item_id).await;
                }
                return Ok(JobOutcome::Completed {
                    result_ref: proposal_id,
                    message: "Pending hub proposal already absent".to_owned(),
                });
            }
            Err(err) => return Err(map_spoke_err(err)),
        };

        if outcome.state == "accepted" {
            if let Some(remote_id) = outcome.memory_id {
                spoke_store::link_forwarded_remote_memory_id(
                    &self.database,
                    &target_local_memory_id,
                    &remote_id,
                )
                .await?;
                return self
                    .run_revise(
                        context,
                        client,
                        memory_item_id,
                        remote_id,
                        revision,
                        revision_nonce,
                    )
                    .await;
            }
            // Accepted and already hard-deleted on hub: nothing to forget, or
            // forward the replacement as a fresh `remember`.
            if matches!(revision, RevisionAction::Correct { .. }) {
                return self.run_remember(context, client, memory_item_id).await;
            }
            return Ok(JobOutcome::Completed {
                result_ref: proposal_id,
                message: "Accepted hub proposal no longer exists on hub".to_owned(),
            });
        }

        // Proposal was withdrawn (or already rejected) before hub acceptance.
        if matches!(revision, RevisionAction::Correct { .. }) {
            return self.run_remember(context, client, memory_item_id).await;
        }
        Ok(JobOutcome::Completed {
            result_ref: proposal_id,
            message: if outcome.withdrawn {
                "Withdrew pending hub proposal after local forget".to_owned()
            } else {
                format!(
                    "Pending hub proposal already {} (no hub forget needed)",
                    outcome.state
                )
            },
        })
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
        if payload
            .hub_url
            .as_deref()
            .is_some_and(|queued_for| !is_same_hub(queued_for, &hub_url))
        {
            return Ok(JobOutcome::Failed {
                code: "hub_changed".to_owned(),
                message: "The Hub address changed after this memory forward was queued.".to_owned(),
            });
        }
        let token = self
            .tokens
            .resolve(settings.credential_ref.as_deref())
            .await?;
        let client =
            SpokeHttpClient::new_with_options(hub_url, token, settings.allow_insecure_http)
                .map_err(|err| AppError::InvalidInput(err.to_string()))?;

        match payload.action {
            MemoryForwardAction::Remember => {
                self.run_remember(context, &client, &payload.memory_item_id)
                    .await
            }
            MemoryForwardAction::Revise {
                target_remote_memory_id,
                revision,
            } => {
                self.run_revise(
                    context,
                    &client,
                    &payload.memory_item_id,
                    target_remote_memory_id,
                    revision,
                    payload.revision_nonce.as_deref(),
                )
                .await
            }
            MemoryForwardAction::RevisePending {
                target_local_memory_id,
                proposal_id,
                revision,
            } => {
                self.run_revise_pending(
                    context,
                    &client,
                    &payload.memory_item_id,
                    target_local_memory_id,
                    proposal_id,
                    revision,
                    payload.revision_nonce.as_deref(),
                )
                .await
            }
        }
    }
}

/// A memory of a Restricted space is not a failure to send: it stays here by
/// the user's own setting.
fn kept_on_this_device(memory_item_id: String) -> JobOutcome {
    JobOutcome::Completed {
        result_ref: memory_item_id,
        message: "Skipped restricted memory (kept on this device)".to_owned(),
    }
}

/// A memory only its own chat, folder or course reads is not the Hub's to have.
fn private_to_this_device(memory_item_id: String) -> JobOutcome {
    JobOutcome::Completed {
        result_ref: memory_item_id,
        message: "Skipped private memory (not shared with hub)".to_owned(),
    }
}

fn restored_here(memory_item_id: String) -> JobOutcome {
    JobOutcome::Completed {
        result_ref: memory_item_id,
        message: "Skipped: the memory was restored before the Hub was asked to forget it"
            .to_owned(),
    }
}

fn is_in_use(item: &MemoryForwardRow) -> bool {
    !item.forgotten && item.state == "active"
}

/// Who may read `item` beyond the chat, folder or course it was learned in.
fn shareable_scope(item: &MemoryForwardRow) -> Option<ShareableMemoryScope<'_>> {
    let is_plain_space_chat =
        item.explorer_root.is_none() && item.program_id.is_none() && item.review_id.is_none();
    effective_shareable_scope(
        item.scope_kind.as_deref(),
        item.scope_key.as_deref(),
        &item.kind,
        &item.conv_space_id,
        is_plain_space_chat,
    )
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

fn deterministic_revise_operation_id(
    instance_id: &InstanceId,
    memory_item_id: &str,
    revision: &RevisionAction,
    revision_nonce: Option<&str>,
) -> Result<OperationId> {
    let kind_tag = match revision {
        RevisionAction::Correct { statement } => {
            let h = hex::encode(Sha256::digest(statement.as_bytes()));
            let short = h.get(..16).unwrap_or(h.as_str());
            format!("correct:{short}")
        }
        RevisionAction::Forget => "forget".to_owned(),
        RevisionAction::Verify => "verify".to_owned(),
    };
    let raw = match revision_nonce.map(str::trim).filter(|s| !s.is_empty()) {
        Some(nonce) => format!(
            "spoke:{}:rev:{memory_item_id}:{kind_tag}:{nonce}",
            instance_id.as_str()
        ),
        None => format!(
            "spoke:{}:rev:{memory_item_id}:{kind_tag}",
            instance_id.as_str()
        ),
    };
    if let Ok(op) = OperationId::new(raw.clone()) {
        return Ok(op);
    }
    let digest = hex::encode(Sha256::digest(raw.as_bytes()));
    OperationId::new(format!("spoke-rev:{digest}"))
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
