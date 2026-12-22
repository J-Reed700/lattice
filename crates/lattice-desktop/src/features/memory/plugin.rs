//! Tauri plugin (`memory`) exposing the global Memory Workspace commands.

use crate::features::memory::commands;
use crate::features::memory::dto::{
    MemoryBulkCommandRequestDto, MemoryBulkCommandResultDto, MemoryCatalogPageDto,
    MemoryCatalogRequestDto, MemoryCommandRequestDto, MemoryCreateRequestDto, MemoryDetailDto,
    MemoryMutationResultDto, MemorySummaryCountsDto,
};
use crate::interfaces::di::Container;
use lattice_core::shared::ipc::ApiError;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime, State,
};

#[tauri::command]
#[specta::specta]
pub async fn memory_list_catalog(
    request: Option<MemoryCatalogRequestDto>,
    container: State<'_, Container>,
) -> Result<MemoryCatalogPageDto, ApiError> {
    commands::memory_list_catalog_impl(container.database(), request)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn memory_get_summary_counts(
    container: State<'_, Container>,
) -> Result<MemorySummaryCountsDto, ApiError> {
    commands::memory_get_summary_counts_impl(container.database())
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn memory_get_detail(
    memory_id: String,
    container: State<'_, Container>,
) -> Result<MemoryDetailDto, ApiError> {
    commands::memory_get_detail_impl(container.database(), memory_id)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn memory_create(
    request: MemoryCreateRequestDto,
    container: State<'_, Container>,
) -> Result<MemoryMutationResultDto, ApiError> {
    let saved = commands::memory_create_impl(
        container.database(),
        container.hub_spoke_trigger().as_ref(),
        request,
    )
    .await
    .map_err(ApiError::from)?;
    container.index_saved_memory(&saved.item_id).await;
    Ok(saved)
}

#[tauri::command]
#[specta::specta]
pub async fn memory_apply_command(
    request: MemoryCommandRequestDto,
    container: State<'_, Container>,
) -> Result<MemoryMutationResultDto, ApiError> {
    let writes_text = request.action.trim() == "correct";
    let saved = commands::memory_apply_command_impl(
        container.database(),
        container.hub_spoke_trigger().as_ref(),
        request,
    )
    .await
    .map_err(ApiError::from)?;
    if writes_text {
        container.index_saved_memory(&saved.item_id).await;
    }
    Ok(saved)
}

#[tauri::command]
#[specta::specta]
pub async fn memory_bulk_command(
    request: MemoryBulkCommandRequestDto,
    container: State<'_, Container>,
) -> Result<MemoryBulkCommandResultDto, ApiError> {
    commands::memory_bulk_command_impl(
        container.database(),
        container.hub_spoke_trigger().as_ref(),
        request,
    )
    .await
    .map_err(ApiError::from)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("memory")
        .invoke_handler(tauri::generate_handler![
            memory_list_catalog,
            memory_get_summary_counts,
            memory_get_detail,
            memory_create,
            memory_apply_command,
            memory_bulk_command,
        ])
        .build()
}
