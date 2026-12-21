//! Memory Hub Tauri plugin exposing the proposal review queue commands.

use crate::features::hub::commands;
use crate::features::hub::dto::{HubProposalDecisionDto, HubProposalPageDto};
use crate::interfaces::di::Container;
use lattice_core::shared::ipc::ApiError;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime, State,
};

#[tauri::command]
#[specta::specta]
pub async fn hub_list_proposals(
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    container: State<'_, Container>,
) -> Result<HubProposalPageDto, ApiError> {
    commands::hub_list_proposals_impl(container.inner(), state, limit, cursor)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_accept_proposal(
    proposal_id: String,
    container: State<'_, Container>,
) -> Result<HubProposalDecisionDto, ApiError> {
    commands::hub_accept_proposal_impl(container.inner(), proposal_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_reject_proposal(
    proposal_id: String,
    container: State<'_, Container>,
) -> Result<HubProposalDecisionDto, ApiError> {
    commands::hub_reject_proposal_impl(container.inner(), proposal_id)
        .await
        .map_err(ApiError::from)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("hub")
        .invoke_handler(tauri::generate_handler![
            hub_list_proposals,
            hub_accept_proposal,
            hub_reject_proposal,
        ])
        .build()
}
