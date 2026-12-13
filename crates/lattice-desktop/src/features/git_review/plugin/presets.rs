//! Saved filters, and what Review keeps per repository.

use super::args;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    FilterDto, PresetDto, RepositorySettingsDto,
};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::shared::ipc::ApiError;
use tauri::State;

/// The presets a repository's filter bar lists: its own and the shared ones.
/// With no `root`, the shared ones alone.
#[tauri::command]
#[specta::specta]
pub async fn git_review_presets(
    root: Option<String>,
    container: State<'_, Container>,
) -> Result<Vec<PresetDto>, ApiError> {
    Ok(container
        .git_review()
        .filters()
        .presets(root.as_deref())
        .await?)
}

/// Saves a filter under a name: a new preset at the end of the list, or, with
/// an `id`, a change to that preset that keeps its place. A `root` of none
/// shares it with every repository.
#[tauri::command]
#[specta::specta]
pub async fn git_review_save_preset(
    id: Option<String>,
    root: Option<String>,
    name: String,
    filter: FilterDto,
    container: State<'_, Container>,
) -> Result<PresetDto, ApiError> {
    let id = id.as_deref().map(args::preset_id).transpose()?;
    let filter = Filter::try_from(filter)?;
    Ok(container
        .git_review()
        .filters()
        .save_preset(id, root, &name, &filter)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn git_review_delete_preset(
    id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let id = args::preset_id(&id)?;
    Ok(container.git_review().filters().delete_preset(&id).await?)
}

/// Puts the repository's presets in the order given, which must name each of
/// them once.
#[tauri::command]
#[specta::specta]
pub async fn git_review_reorder_presets(
    root: Option<String>,
    ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let order = ids
        .iter()
        .map(|id| args::preset_id(id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(container
        .git_review()
        .filters()
        .reorder_presets(root.as_deref(), &order)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn git_review_repository_settings(
    root: String,
    container: State<'_, Container>,
) -> Result<RepositorySettingsDto, ApiError> {
    Ok(container
        .git_review()
        .filters()
        .repository_settings(&root)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn git_review_set_repository_settings(
    settings: RepositorySettingsDto,
    container: State<'_, Container>,
) -> Result<RepositorySettingsDto, ApiError> {
    Ok(container
        .git_review()
        .filters()
        .set_repository_settings(settings)
        .await?)
}
