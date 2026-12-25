//! Memory Hub Tauri plugin (`hub`) exposing proposal review, client/grant
//! management, vault sensitivity, in-app host lifecycle, spoke sync, and
//! metadata-only audit commands.

use crate::features::hub::commands;
use crate::features::hub::commands::host_spoke::HostRestart;
use crate::features::hub::di;
use crate::features::hub::dto::{
    HubAccessMatrixPreviewDto, HubAuditPageDto, HubAuditQueryDto, HubBulkAcceptProposalsDto,
    HubClientDto, HubClientMemoryVisibilityDto, HubClientTokenResultDto,
    HubConnectionTestResultDto, HubCreateClientRequestDto, HubDocumentProvenanceDto, HubGrantDto,
    HubHostStatusDto, HubProposalDecisionDto, HubProposalPageDto, HubSaveHostConfigRequestDto,
    HubSaveSpokeConfigRequestDto, HubSensitivityImpactDto, HubSpokeStatusDto, HubStagingStatusDto,
    HubVaultsOverviewDto,
};
use crate::features::hub::repository::spoke_store::SpokeRole;
use crate::features::hub::runtime_host::HubHostController;
use crate::features::hub::uplink::EnvOrFileTokenProvider;
use crate::interfaces::di::Container;
use lattice_core::shared::error::AppError;
use lattice_core::shared::ipc::ApiError;
use tauri::{
    plugin::{Builder, TauriPlugin},
    AppHandle, Manager, Runtime, State,
};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
#[specta::specta]
pub async fn hub_list_proposals(
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    container: State<'_, Container>,
) -> Result<HubProposalPageDto, ApiError> {
    commands::hub_list_proposals_impl(container.database(), state, limit, cursor)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_pending_proposal_count(container: State<'_, Container>) -> Result<u32, ApiError> {
    commands::hub_pending_proposal_count_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_accept_proposal(
    proposal_id: String,
    container: State<'_, Container>,
) -> Result<HubProposalDecisionDto, ApiError> {
    commands::hub_accept_proposal_impl(container.database(), proposal_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_reject_proposal(
    proposal_id: String,
    container: State<'_, Container>,
) -> Result<HubProposalDecisionDto, ApiError> {
    commands::hub_reject_proposal_impl(container.database(), proposal_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_accept_owner_proposals(
    container: State<'_, Container>,
) -> Result<HubBulkAcceptProposalsDto, ApiError> {
    commands::hub_accept_owner_proposals_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_list_clients(
    container: State<'_, Container>,
) -> Result<Vec<HubClientDto>, ApiError> {
    commands::clients::hub_list_clients_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_create_client(
    request: HubCreateClientRequestDto,
    container: State<'_, Container>,
) -> Result<HubClientTokenResultDto, ApiError> {
    commands::clients::hub_create_client_impl(container.database(), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_update_client_grant(
    client_id: String,
    grant: HubGrantDto,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    commands::clients::hub_update_client_grant_impl(container.database(), client_id, grant)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_rotate_client_token(
    client_id: String,
    container: State<'_, Container>,
) -> Result<HubClientTokenResultDto, ApiError> {
    commands::clients::hub_rotate_client_token_impl(container.database(), client_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_revoke_client(
    client_id: String,
    container: State<'_, Container>,
) -> Result<bool, ApiError> {
    commands::clients::hub_revoke_client_impl(container.database(), client_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_preview_client_access(
    grant: HubGrantDto,
    container: State<'_, Container>,
) -> Result<HubAccessMatrixPreviewDto, ApiError> {
    commands::clients::hub_preview_client_access_impl(container.database(), grant)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_preview_memory_access(
    memory_id: String,
    container: State<'_, Container>,
) -> Result<Vec<HubClientMemoryVisibilityDto>, ApiError> {
    commands::clients::hub_preview_memory_access_impl(container.database(), memory_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_list_vaults(
    container: State<'_, Container>,
) -> Result<HubVaultsOverviewDto, ApiError> {
    commands::vaults::hub_list_vaults_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_preview_sensitivity_change(
    space_id: String,
    next_sensitivity: String,
    container: State<'_, Container>,
) -> Result<HubSensitivityImpactDto, ApiError> {
    commands::vaults::hub_preview_sensitivity_change_impl(
        container.database(),
        space_id,
        next_sensitivity,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_set_space_sensitivity(
    space_id: String,
    sensitivity: String,
    confirmed_gaining_client_ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<HubSensitivityImpactDto, ApiError> {
    commands::vaults::hub_set_space_sensitivity_impl(
        container.database(),
        space_id,
        sensitivity,
        confirmed_gaining_client_ids,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_set_default_vault_sensitivity(
    sensitivity: String,
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<(), ApiError> {
    commands::vaults::hub_set_default_vault_sensitivity_impl(container.database(), sensitivity)
        .await
        .map_err(ApiError::from)?;
    // A running server read the level when it started.
    if matches!(
        controller.status().await,
        crate::features::hub::runtime_host::HubHostRuntimeState::Running { .. }
    ) {
        di::restart_in_app_host(container.inner(), controller.inner())
            .await
            .map_err(ApiError::from)?;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn hub_set_uplink_space(
    space_id: String,
    enabled: bool,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    commands::vaults::hub_set_uplink_space_impl(container.database(), space_id, enabled)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_get_host_status(
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<HubHostStatusDto, ApiError> {
    commands::host_spoke::hub_get_host_status_impl(container.database(), controller.inner())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_save_host_config(
    request: HubSaveHostConfigRequestDto,
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<HubHostStatusDto, ApiError> {
    let saved = commands::host_spoke::hub_save_host_config_impl(
        container.database(),
        controller.inner(),
        request,
    )
    .await
    .map_err(ApiError::from)?;
    match saved.restart {
        HostRestart::NotNeeded => Ok(saved.status),
        HostRestart::ToMove => di::start_in_app_host(container.inner(), controller.inner()).await,
        HostRestart::ToApplyAccess => {
            di::restart_in_app_host(container.inner(), controller.inner()).await
        }
    }
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_start_host(
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<HubHostStatusDto, ApiError> {
    di::start_in_app_host(container.inner(), controller.inner())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_stop_host(
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<HubHostStatusDto, ApiError> {
    commands::host_spoke::hub_stop_host_impl(container.database(), controller.inner())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_get_spoke_status(
    container: State<'_, Container>,
) -> Result<HubSpokeStatusDto, ApiError> {
    commands::host_spoke::hub_get_spoke_status_impl(container.database(), &EnvOrFileTokenProvider)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_save_spoke_config(
    request: HubSaveSpokeConfigRequestDto,
    container: State<'_, Container>,
    controller: State<'_, HubHostController>,
) -> Result<HubSpokeStatusDto, ApiError> {
    let saved = commands::host_spoke::hub_save_spoke_config_impl(
        container.database(),
        container.core.data_dir(),
        &EnvOrFileTokenProvider,
        Some(container.jobs()),
        request,
    )
    .await
    .map_err(ApiError::from)?;
    // A Spoke has no page to see or stop a server of its own from.
    if saved.role == SpokeRole::Spoke.as_str() {
        commands::host_spoke::hub_stop_host_impl(container.database(), controller.inner())
            .await
            .map_err(ApiError::from)?;
    }
    Ok(saved)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_test_hub_connection(
    hub_url: Option<String>,
    token: Option<String>,
    container: State<'_, Container>,
) -> Result<HubConnectionTestResultDto, ApiError> {
    commands::host_spoke::hub_test_hub_connection_impl(
        container.database(),
        &EnvOrFileTokenProvider,
        hub_url,
        token,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_uplink_document(
    document_id: String,
    target_vault: Option<String>,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    commands::host_spoke::hub_uplink_document_impl(
        container.database(),
        std::sync::Arc::clone(container.jobs()),
        document_id,
        target_vault,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_start_pull_sync(
    disconnect: bool,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    commands::host_spoke::hub_start_pull_sync_impl(
        container.database(),
        std::sync::Arc::clone(container.jobs()),
        disconnect,
    )
    .await
    .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_list_audit_entries(
    query: Option<HubAuditQueryDto>,
    container: State<'_, Container>,
) -> Result<HubAuditPageDto, ApiError> {
    commands::audit::hub_list_audit_entries_impl(container.database(), query)
        .await
        .map_err(ApiError::from)
}

/// Exports the matching entries to a file the user picks here, so the webview
/// never names a path. Returns how many, or nothing when the user cancels.
#[tauri::command]
#[specta::specta]
pub async fn hub_export_audit_jsonl<R: Runtime>(
    query: Option<HubAuditQueryDto>,
    app: AppHandle<R>,
    container: State<'_, Container>,
) -> Result<Option<u64>, ApiError> {
    let picked = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Export audit log")
            .set_file_name("lattice-hub-audit.jsonl")
            .add_filter("JSON Lines", &["jsonl"])
            .blocking_save_file()
            .and_then(|picked| picked.into_path().ok())
    })
    .await
    .map_err(|error| {
        AppError::InternalError(format!("The file dialog stopped unexpectedly: {error}"))
    })?;
    let Some(target) = picked else {
        return Ok(None);
    };
    commands::audit::hub_export_audit_jsonl_impl(container.database(), query, &target)
        .await
        .map(Some)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_get_document_provenance(
    document_id: String,
    container: State<'_, Container>,
) -> Result<Option<HubDocumentProvenanceDto>, ApiError> {
    commands::audit::hub_get_document_provenance_impl(container.database(), document_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_get_staging_status(
    container: State<'_, Container>,
) -> Result<HubStagingStatusDto, ApiError> {
    commands::audit::hub_get_staging_status_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn hub_sweep_staged_blobs(container: State<'_, Container>) -> Result<u32, ApiError> {
    commands::audit::hub_sweep_staged_blobs_impl(container.database(), container.core.data_dir())
        .await
        .map_err(ApiError::from)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("hub")
        .setup(|app, _api| {
            app.manage(HubHostController::new());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            hub_list_proposals,
            hub_pending_proposal_count,
            hub_accept_proposal,
            hub_reject_proposal,
            hub_accept_owner_proposals,
            hub_list_clients,
            hub_create_client,
            hub_update_client_grant,
            hub_rotate_client_token,
            hub_revoke_client,
            hub_preview_client_access,
            hub_preview_memory_access,
            hub_list_vaults,
            hub_preview_sensitivity_change,
            hub_set_space_sensitivity,
            hub_set_default_vault_sensitivity,
            hub_set_uplink_space,
            hub_get_host_status,
            hub_save_host_config,
            hub_start_host,
            hub_stop_host,
            hub_get_spoke_status,
            hub_save_spoke_config,
            hub_test_hub_connection,
            hub_uplink_document,
            hub_start_pull_sync,
            hub_list_audit_entries,
            hub_export_audit_jsonl,
            hub_get_document_provenance,
            hub_get_staging_status,
            hub_sweep_staged_blobs,
        ])
        .build()
}
