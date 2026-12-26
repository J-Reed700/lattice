//! Durable `hub.memory_forward` job handler and enqueue service on `JobRuntime`
//! (design §10: spoke `MemoryForwarding = Off | ProposeToHub`).

use crate::features::hub::repository::spoke_store::{
    self, ForwardedTarget, MemoryForwardRow, MemoryForwarding, SpokeRole,
};
use crate::features::hub::scope::parse_timestamp;
use crate::features::hub::spoke_client::{
    is_same_hub, SpokeError, SpokeHttpClient, SpokeRememberOutcome,
};
use crate::features::hub::uplink::SpokeTokenProvider;
use async_trait::async_trait;
use lattice_core::domain::conversation::memory::{effective_shareable_scope, ShareableMemoryScope};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobKindRegistration, JobOutcome, RecoveryPolicy,
};
use lattice_hub::domain::{
    ErrorCode, FactKind, FactScope, InstanceId, MemoryId, OperationId, ProposeRequest,
    ReviseRequest, RevisionAction, Validity, VaultId,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;

mod queue;

pub use queue::HubMemoryForwardingService;

/// Durable job kind identifier registered on `JobRuntime`.
pub const HUB_MEMORY_FORWARD_JOB_KIND: &str = "hub.memory_forward";

const MEMORY_INACTIVE: &str = "memory_inactive";
const MEMORY_NOT_FOUND: &str = "memory_not_found";
const HUB_MEMORY_NOT_FOUND: &str = "hub_memory_not_found";

/// The failures that leave the Hub nothing to hear about. After any other, what
/// happened here is still news to it.
pub const NOTHING_LEFT_TO_FORWARD: [&str; 3] =
    [MEMORY_INACTIVE, MEMORY_NOT_FOUND, HUB_MEMORY_NOT_FOUND];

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
            return Ok(memory_not_found(memory_item_id));
        };
        if !is_in_use(&item) {
            // It may have reached the Hub before it was forgotten here, with
            // taking it back interrupted. This is the retry.
            return match spoke_store::lookup_forwarded_target(&self.database, &item.id).await? {
                Some(target) => self.take_back(context, client, &item.id, target).await,
                None => Ok(JobOutcome::Failed {
                    code: MEMORY_INACTIVE.to_owned(),
                    message: "Inactive or forgotten memories are not forwarded to the hub"
                        .to_owned(),
                }),
            };
        }
        if item.is_restricted {
            return Ok(kept_on_this_device(item.id));
        }
        if shareable_scope(&item).is_none() {
            return Ok(private_to_this_device(item.id));
        }
        // This is the retry of one that went as a new memory. The Hub knows it by
        // its operation, and answers as it did then.
        if self.was_sent_on_its_own(&item.id).await? {
            return self.propose(context, client, item).await;
        }

        // Sent as a new memory, a correction would leave the Hub with the text
        // it replaces as well.
        match self
            .earlier_version_on_hub(context, client, &item.id)
            .await?
        {
            EarlierVersion::OnHub { remote_id, .. } => {
                let correction = RevisionAction::Correct {
                    statement: item.statement.clone(),
                };
                self.run_revise(
                    context,
                    client,
                    &item.id,
                    remote_id,
                    correction,
                    Some(&item.id),
                )
                .await
            }
            EarlierVersion::NotOnHub => self.propose(context, client, item).await,
            EarlierVersion::Stopped => Ok(JobOutcome::Stopped),
        }
    }

    /// Proposes `item` to the Hub as a memory it does not have.
    async fn propose(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        item: MemoryForwardRow,
    ) -> Result<JobOutcome> {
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
        let outcome = result?;
        // A persistence error is returned so that the job is retried (the Hub's
        // `remember` is idempotent on `operation_id`): the record is what pull
        // sync, withdrawal and later revisions find the memory by.
        spoke_store::record_forwarded_memory(
            &self.database,
            &item.id,
            operation_id.as_str(),
            outcome.proposal_id.as_deref(),
            outcome.memory_id.as_deref(),
        )
        .await?;
        if let Some(taken_back) = self
            .take_back_if_no_longer_used(context, client, &item.id, &outcome)
            .await?
        {
            return Ok(taken_back);
        }
        if !self
            .forget_earlier_version(context, client, &item.id)
            .await?
        {
            return Ok(JobOutcome::Stopped);
        }
        Ok(forwarded("memory", &item.id, &outcome))
    }

    /// Forgets the version that `memory_item_id` replaces, which may have reached
    /// the Hub while the newer one was being sent as a memory of its own. Returns
    /// false if the job was told to stop first, so that it runs again.
    async fn forget_earlier_version(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
    ) -> Result<bool> {
        match self
            .earlier_version_on_hub(context, client, memory_item_id)
            .await?
        {
            EarlierVersion::OnHub {
                local_memory_id,
                remote_id,
            } => {
                let outcome = self
                    .forget_on_hub(context, client, &local_memory_id, remote_id, None)
                    .await?;
                Ok(!matches!(outcome, JobOutcome::Stopped))
            }
            EarlierVersion::NotOnHub => Ok(true),
            EarlierVersion::Stopped => Ok(false),
        }
    }

    /// Whether a memory went to the Hub as a new one, and not as the correction
    /// of one the Hub had.
    async fn was_sent_on_its_own(&self, memory_item_id: &str) -> Result<bool> {
        let sent_as = spoke_store::forwarded_operation_id(&self.database, memory_item_id).await?;
        self.is_its_own_operation(memory_item_id, sent_as.as_deref())
    }

    fn is_its_own_operation(&self, memory_item_id: &str, sent_as: Option<&str>) -> Result<bool> {
        let own = deterministic_operation_id(&self.instance_id, memory_item_id)?;
        Ok(sent_as == Some(own.as_str()))
    }

    /// Whether a later version of a memory puts it right on the Hub: one is in
    /// use, and none went there as a memory of its own, which is what happens to
    /// one sent before this one got there.
    async fn is_left_to_a_later_version(&self, memory_item_id: &str) -> Result<bool> {
        let mut one_is_in_use = false;
        for later in spoke_store::later_versions(&self.database, memory_item_id).await? {
            if self.is_its_own_operation(&later.local_memory_id, later.operation_id.as_deref())? {
                return Ok(false);
            }
            one_is_in_use |= later.is_in_use;
        }
        Ok(one_is_in_use)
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
        let local =
            spoke_store::load_memory_item_for_forwarding(&self.database, memory_item_id).await?;
        match revision {
            RevisionAction::Correct { .. } => {
                let Some(item) = local else {
                    return Ok(memory_not_found(memory_item_id));
                };
                // Only a correction carries text; a forget or a check of a memory
                // the Hub already has gives nothing away. Text forgotten or
                // replaced since is not sent: whatever did that has its own job.
                if !is_in_use(&item) {
                    return Ok(no_longer_used(item.id));
                }
                if item.is_restricted {
                    return Ok(kept_on_this_device(item.id));
                }
                // The Hub has the earlier text, from before the memory was
                // narrowed to its chat, folder or course.
                if shareable_scope(&item).is_none() {
                    return Ok(private_to_this_device(item.id));
                }
                self.correct_on_hub(
                    context,
                    client,
                    item,
                    target_remote_memory_id,
                    revision,
                    revision_nonce,
                )
                .await
            }
            RevisionAction::Forget => {
                if let Some(skipped) = local.and_then(no_longer_to_be_forgotten) {
                    return Ok(skipped);
                }
                self.forget_on_hub(
                    context,
                    client,
                    memory_item_id,
                    target_remote_memory_id,
                    revision_nonce,
                )
                .await
            }
            RevisionAction::Verify => {
                let sent = self
                    .send_revision(
                        context,
                        client,
                        memory_item_id,
                        target_remote_memory_id,
                        revision,
                        revision_nonce,
                    )
                    .await?;
                Ok(match sent {
                    Revised::Sent { outcome, .. } => {
                        forwarded("memory revision", memory_item_id, &outcome)
                    }
                    Revised::NotOnHub => JobOutcome::Failed {
                        code: HUB_MEMORY_NOT_FOUND.to_owned(),
                        message: "The Hub no longer has this memory".to_owned(),
                    },
                    Revised::Stopped => JobOutcome::Stopped,
                })
            }
        }
    }

    /// Asks the Hub to replace one of its memories with the text of `item`.
    async fn correct_on_hub(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        item: MemoryForwardRow,
        remote_id: String,
        correction: RevisionAction,
        revision_nonce: Option<&str>,
    ) -> Result<JobOutcome> {
        let (outcome, operation_id) = match self
            .send_revision(
                context,
                client,
                &item.id,
                remote_id,
                correction,
                revision_nonce,
            )
            .await?
        {
            Revised::Sent {
                outcome,
                operation_id,
            } => (outcome, operation_id),
            // Nothing left to correct, so the text goes as a memory of its own.
            Revised::NotOnHub => return self.propose(context, client, item).await,
            Revised::Stopped => return Ok(JobOutcome::Stopped),
        };
        // Recorded for a correction alone, whose `item` is the new version, so
        // that accepting it on the Hub leads back here without a duplicate. A
        // check or a forget must never replace the operation the memory was
        // first sent with.
        spoke_store::record_forwarded_memory(
            &self.database,
            &item.id,
            operation_id.as_str(),
            outcome.proposal_id.as_deref(),
            outcome.memory_id.as_deref(),
        )
        .await?;
        if let Some(taken_back) = self
            .take_back_if_no_longer_used(context, client, &item.id, &outcome)
            .await?
        {
            return Ok(taken_back);
        }
        Ok(forwarded("memory revision", &item.id, &outcome))
    }

    /// Asks the Hub to forget one of its memories.
    async fn forget_on_hub(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        local_memory_id: &str,
        remote_id: String,
        revision_nonce: Option<&str>,
    ) -> Result<JobOutcome> {
        // Before sending, so a sync that sees the Hub's answer first already
        // knows who asked.
        spoke_store::record_forget_requested_here(&self.database, local_memory_id, &remote_id)
            .await?;
        let sent = self
            .send_revision(
                context,
                client,
                local_memory_id,
                remote_id.clone(),
                RevisionAction::Forget,
                revision_nonce,
            )
            .await?;
        Ok(match sent {
            Revised::Sent { outcome, .. } => {
                forwarded("memory revision", local_memory_id, &outcome)
            }
            Revised::NotOnHub => JobOutcome::Completed {
                result_ref: remote_id,
                message: "The Hub no longer has this memory".to_owned(),
            },
            Revised::Stopped => JobOutcome::Stopped,
        })
    }

    async fn send_revision(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        local_memory_id: &str,
        remote_id: String,
        revision: RevisionAction,
        revision_nonce: Option<&str>,
    ) -> Result<Revised> {
        let operation_id = deterministic_revise_operation_id(
            &self.instance_id,
            local_memory_id,
            &revision,
            revision_nonce,
        )?;
        let target = MemoryId::new(remote_id)
            .map_err(|err| AppError::InvalidInput(format!("Invalid target memory id: {err}")))?;
        let req = ReviseRequest::new(operation_id.clone(), target, revision, None, Vec::new())
            .map_err(|err| AppError::InvalidInput(err.to_string()))?;
        let Some(result) = context.until_cancelled(client.revise(&req)).await else {
            return Ok(Revised::Stopped);
        };
        match result {
            Ok(outcome) => Ok(Revised::Sent {
                outcome,
                operation_id,
            }),
            Err(SpokeError::Tool { code, .. }) if code == ErrorCode::NotFound.as_str() => {
                Ok(Revised::NotOnHub)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Closes the gap between reading a memory and recording what the Hub made
    /// of it: forgotten or replaced meanwhile, it must not stay there.
    async fn take_back_if_no_longer_used(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
        sent: &SpokeRememberOutcome,
    ) -> Result<Option<JobOutcome>> {
        let now =
            spoke_store::load_memory_item_for_forwarding(&self.database, memory_item_id).await?;
        if now.as_ref().is_some_and(is_in_use) {
            return Ok(None);
        }
        let target = match (&sent.memory_id, &sent.proposal_id) {
            (Some(remote_id), _) => ForwardedTarget::RemoteMemory(remote_id.clone()),
            (None, Some(proposal_id)) => ForwardedTarget::PendingProposal(proposal_id.clone()),
            (None, None) => return Ok(None),
        };
        self.take_back(context, client, memory_item_id, target)
            .await
            .map(Some)
    }

    /// Takes back what the Hub was sent of a memory that is no longer in use here.
    async fn take_back(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
        target: ForwardedTarget,
    ) -> Result<JobOutcome> {
        if self.was_sent_on_its_own(memory_item_id).await?
            && !self
                .forget_earlier_version(context, client, memory_item_id)
                .await?
        {
            return Ok(JobOutcome::Stopped);
        }
        let remote_id = match target {
            ForwardedTarget::RemoteMemory(remote_id) => remote_id,
            ForwardedTarget::PendingProposal(proposal_id) => {
                match self
                    .withdraw(context, client, memory_item_id, &proposal_id)
                    .await?
                {
                    Withdrawal::Accepted(remote_id) => remote_id,
                    Withdrawal::Gone(message) => {
                        return Ok(JobOutcome::Completed {
                            result_ref: proposal_id,
                            message,
                        })
                    }
                    Withdrawal::Stopped => return Ok(JobOutcome::Stopped),
                }
            }
        };
        if self.is_left_to_a_later_version(memory_item_id).await? {
            return Ok(no_longer_used(memory_item_id.to_owned()));
        }
        self.forget_on_hub(context, client, memory_item_id, remote_id, None)
            .await
    }

    /// Withdraws a proposal, unless the Hub's owner has accepted it already.
    async fn withdraw(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        local_memory_id: &str,
        proposal_id: &str,
    ) -> Result<Withdrawal> {
        let Some(result) = context
            .until_cancelled(client.withdraw_proposal(proposal_id))
            .await
        else {
            return Ok(Withdrawal::Stopped);
        };
        let message = match result {
            Ok(outcome) if outcome.state == "accepted" => match outcome.memory_id {
                Some(remote_id) => {
                    spoke_store::link_forwarded_remote_memory_id(
                        &self.database,
                        local_memory_id,
                        &remote_id,
                    )
                    .await?;
                    return Ok(Withdrawal::Accepted(remote_id));
                }
                None => "Accepted hub proposal no longer exists on hub".to_owned(),
            },
            Ok(outcome) if outcome.withdrawn => {
                "Withdrew pending hub proposal after local forget".to_owned()
            }
            Ok(outcome) => format!(
                "Pending hub proposal already {} (no hub forget needed)",
                outcome.state
            ),
            // The Hub said so itself (`{"code":"not_found"}`). An older one without
            // the route answers a plain 404, which fails the job instead of
            // silently dropping the revision.
            Err(SpokeError::NotFound(_)) => "Pending hub proposal already absent".to_owned(),
            Err(err) => return Err(err.into()),
        };
        spoke_store::clear_forwarded_proposal(&self.database, local_memory_id, proposal_id).await?;
        Ok(Withdrawal::Gone(message))
    }

    /// Finds the latest version before `memory_item_id` that the Hub has. One
    /// still waiting for its owner is withdrawn, since nobody uses it any more.
    async fn earlier_version_on_hub(
        &self,
        context: &JobContext,
        client: &SpokeHttpClient,
        memory_item_id: &str,
    ) -> Result<EarlierVersion> {
        for earlier in spoke_store::earlier_versions_on_hub(&self.database, memory_item_id).await? {
            let remote_id = match earlier.target {
                ForwardedTarget::RemoteMemory(remote_id) => remote_id,
                ForwardedTarget::PendingProposal(proposal_id) => {
                    match self
                        .withdraw(context, client, &earlier.local_memory_id, &proposal_id)
                        .await?
                    {
                        Withdrawal::Accepted(remote_id) => remote_id,
                        Withdrawal::Gone(_) => continue,
                        Withdrawal::Stopped => return Ok(EarlierVersion::Stopped),
                    }
                }
            };
            return Ok(EarlierVersion::OnHub {
                local_memory_id: earlier.local_memory_id,
                remote_id,
            });
        }
        Ok(EarlierVersion::NotOnHub)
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
            if let Some(skipped) = local.and_then(no_longer_to_be_forgotten) {
                return Ok(skipped);
            }
        }
        let remote_id = match self
            .withdraw(context, client, &target_local_memory_id, &proposal_id)
            .await?
        {
            Withdrawal::Accepted(remote_id) => remote_id,
            Withdrawal::Stopped => return Ok(JobOutcome::Stopped),
            Withdrawal::Gone(message) => {
                if matches!(revision, RevisionAction::Correct { .. }) {
                    return self.run_remember(context, client, memory_item_id).await;
                }
                // What was withdrawn may itself have been a correction, of a
                // memory the Hub still has.
                match self
                    .earlier_version_on_hub(context, client, &target_local_memory_id)
                    .await?
                {
                    EarlierVersion::OnHub { remote_id, .. } => remote_id,
                    EarlierVersion::NotOnHub => {
                        return Ok(JobOutcome::Completed {
                            result_ref: proposal_id,
                            message,
                        })
                    }
                    EarlierVersion::Stopped => return Ok(JobOutcome::Stopped),
                }
            }
        };
        self.run_revise(
            context,
            client,
            memory_item_id,
            remote_id,
            revision,
            revision_nonce,
        )
        .await
    }
}

/// What came of asking the Hub to revise one of its memories.
enum Revised {
    Sent {
        outcome: SpokeRememberOutcome,
        operation_id: OperationId,
    },
    NotOnHub,
    Stopped,
}

/// What came of withdrawing a proposal.
enum Withdrawal {
    /// Accepted before it could be withdrawn, as this memory of the Hub.
    Accepted(String),
    /// Nothing is left of it on the Hub, for the reason given.
    Gone(String),
    Stopped,
}

enum EarlierVersion {
    OnHub {
        local_memory_id: String,
        remote_id: String,
    },
    NotOnHub,
    Stopped,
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
        let token = match self
            .tokens
            .resolve(settings.credential_ref.as_deref())
            .await
        {
            Ok(token) => token,
            Err(err) => {
                return Ok(JobOutcome::Failed {
                    code: "token_unavailable".to_owned(),
                    message: err.to_string(),
                })
            }
        };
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

/// Forgotten or replaced since the job was queued, so there is nothing to send.
fn no_longer_used(memory_item_id: String) -> JobOutcome {
    JobOutcome::Completed {
        result_ref: memory_item_id,
        message: "Skipped: the memory was forgotten or replaced before it was sent".to_owned(),
    }
}

fn memory_not_found(memory_item_id: &str) -> JobOutcome {
    JobOutcome::Failed {
        code: MEMORY_NOT_FOUND.to_owned(),
        message: format!("Memory item {memory_item_id} no longer exists"),
    }
}

fn forwarded(what: &str, memory_item_id: &str, outcome: &SpokeRememberOutcome) -> JobOutcome {
    let result_ref = outcome
        .proposal_id
        .clone()
        .or(outcome.memory_id.clone())
        .unwrap_or_else(|| memory_item_id.to_owned());
    let message = format!(
        "Forwarded {what} as {} (id={result_ref})",
        outcome.disposition
    );
    JobOutcome::Completed {
        result_ref,
        message,
    }
}

/// Why the Hub need not forget `item` after all: it was restored here, and may
/// have been corrected since, which the correction tells the Hub.
fn no_longer_to_be_forgotten(item: MemoryForwardRow) -> Option<JobOutcome> {
    let corrected_since = item.superseded_by.is_some() && !item.forgotten;
    (is_in_use(&item) || corrected_since).then(|| JobOutcome::Completed {
        result_ref: item.id,
        message: "Skipped: the memory was restored before the Hub was asked to forget it"
            .to_owned(),
    })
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
