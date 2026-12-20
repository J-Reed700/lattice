//! Thin command handlers backing the `hub` Tauri plugin (zero `sqlx`).

use crate::features::hub::dto::{HubProposalDecisionDto, HubProposalDto};
use crate::features::hub::repository::proposal_store;
use crate::interfaces::di::Container;
use lattice_core::shared::error::{AppError, Result};
use lattice_hub::domain::HubError;

fn map_hub_err(err: HubError) -> AppError {
    match err {
        HubError::NotFound => AppError::NotFound("Hub proposal not found".into()),
        HubError::InvalidQuery(msg) => AppError::InvalidInput(msg),
        HubError::Denied(denied) => AppError::PermissionDenied(denied.to_string()),
        other => AppError::InternalError(other.to_string()),
    }
}

pub async fn hub_list_proposals_impl(
    container: &Container,
    state: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<HubProposalDto>> {
    proposal_store::list_proposals(container.database(), state.as_deref(), limit)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_accept_proposal_impl(
    container: &Container,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::accept_proposal(container.database(), &proposal_id)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_reject_proposal_impl(
    container: &Container,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::reject_proposal(container.database(), &proposal_id)
        .await
        .map_err(map_hub_err)
}
