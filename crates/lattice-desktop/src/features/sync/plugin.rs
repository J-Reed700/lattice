//! Tauri plugin for E2EE multi-device sync (`plugin:sync|*`).

use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime, State,
};

use lattice_core::shared::ipc::ApiError;

use crate::features::sync::dto::{
    SyncConfigureRequestDto, SyncConflictDto, SyncGetStatusRequestDto, SyncListConflictsRequestDto,
    SyncResolveConflictRequestDto, SyncRunResultDto, SyncStatusDto,
};
use crate::features::sync::service::ConfigureSyncInput;
use crate::interfaces::di::Container;

#[tauri::command]
#[specta::specta]
pub async fn sync_get_status(
    request: Option<SyncGetStatusRequestDto>,
    container: State<'_, Container>,
) -> Result<SyncStatusDto, ApiError> {
    let query_remote = request.map(|r| r.query_remote).unwrap_or(false);
    container
        .inner()
        .sync_service()
        .get_status(query_remote)
        .await
        .map(SyncStatusDto::from)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_configure(
    request: SyncConfigureRequestDto,
    container: State<'_, Container>,
) -> Result<SyncStatusDto, ApiError> {
    container
        .inner()
        .sync_service()
        .configure(ConfigureSyncInput {
            server_url: request.server_url,
            device_name: request.device_name,
            bearer_token: request.bearer_token,
            passphrase: request.passphrase,
        })
        .await
        .map(SyncStatusDto::from)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_register_device(
    container: State<'_, Container>,
) -> Result<SyncStatusDto, ApiError> {
    container
        .inner()
        .sync_service()
        .register_device()
        .await
        .map(SyncStatusDto::from)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_now(container: State<'_, Container>) -> Result<SyncRunResultDto, ApiError> {
    container
        .inner()
        .sync_service()
        .sync_now()
        .await
        .map(SyncRunResultDto::from)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_list_conflicts(
    request: Option<SyncListConflictsRequestDto>,
    container: State<'_, Container>,
) -> Result<Vec<SyncConflictDto>, ApiError> {
    let include_resolved = request.map(|r| r.include_resolved).unwrap_or(false);
    let conflicts = container
        .inner()
        .sync_service()
        .list_conflicts(include_resolved)
        .await
        .map_err(ApiError::from)?;
    Ok(conflicts.into_iter().map(SyncConflictDto::from).collect())
}

#[tauri::command]
#[specta::specta]
pub async fn sync_resolve_conflict(
    request: SyncResolveConflictRequestDto,
    container: State<'_, Container>,
) -> Result<SyncConflictDto, ApiError> {
    container
        .inner()
        .sync_service()
        .resolve_conflict(
            request.conflict_id,
            request.resolution.into(),
            request.merged_title,
            request.merged_content,
        )
        .await
        .map(SyncConflictDto::from)
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_disconnect(container: State<'_, Container>) -> Result<SyncStatusDto, ApiError> {
    container
        .inner()
        .sync_service()
        .disconnect()
        .await
        .map(SyncStatusDto::from)
        .map_err(ApiError::from)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("sync")
        .invoke_handler(tauri::generate_handler![
            sync_get_status,
            sync_configure,
            sync_register_device,
            sync_now,
            sync_list_conflicts,
            sync_resolve_conflict,
            sync_disconnect,
        ])
        .build()
}
