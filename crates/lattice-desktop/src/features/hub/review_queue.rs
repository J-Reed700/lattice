//! Hub `ReviewQueue` adapter backed by `hub_proposals`.

use crate::features::hub::repository::proposal_store;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, HubResult, Proposal, ProposalId, QueueReceipt, WithdrawReceipt,
};
use lattice_hub::ports::ReviewQueue;

/// Persists memory proposals idempotently keyed on `(client_id, operation_id)`.
pub struct SqlReviewQueue {
    database: Database,
}

impl SqlReviewQueue {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

#[async_trait]
impl ReviewQueue for SqlReviewQueue {
    async fn enqueue(&self, proposal: Proposal) -> HubResult<QueueReceipt> {
        proposal_store::enqueue_proposal(&self.database, &proposal).await
    }

    async fn withdraw(
        &self,
        client: &ClientId,
        proposal_id: &ProposalId,
    ) -> HubResult<WithdrawReceipt> {
        proposal_store::withdraw_proposal(&self.database, client, proposal_id).await
    }
}
