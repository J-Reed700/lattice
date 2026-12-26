//! Review lens commands: per-review lens updates and saved reusable lenses.

use super::args;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    GitReviewDto, ReviewLensDto, SaveReviewLensInputDto, SavedReviewLensDto,
};
use lattice_core::domain::git_review::ReviewLens;
use lattice_core::shared::ipc::ApiError;
use tauri::State;

/// Updates the review lens attached to `review_id` and returns the refreshed
/// review summary.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_lens(
    review_id: String,
    lens: ReviewLensDto,
    container: State<'_, Container>,
) -> Result<GitReviewDto, ApiError> {
    let id = args::review_id(&review_id)?;
    let lens = ReviewLens::try_from(lens)?;
    Ok(container.git_review().lenses().set_lens(&id, lens).await?)
}

/// Lists all saved reusable review lenses in display order.
#[tauri::command]
#[specta::specta]
pub async fn git_review_lenses(
    container: State<'_, Container>,
) -> Result<Vec<SavedReviewLensDto>, ApiError> {
    Ok(container.git_review().lenses().list().await?)
}

/// Creates or updates a saved reusable review lens.
#[tauri::command]
#[specta::specta]
pub async fn git_review_save_lens(
    input: SaveReviewLensInputDto,
    container: State<'_, Container>,
) -> Result<SavedReviewLensDto, ApiError> {
    Ok(container.git_review().lenses().save(input).await?)
}

/// Deletes a saved reusable review lens by id.
#[tauri::command]
#[specta::specta]
pub async fn git_review_delete_lens(
    id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let id = args::lens_id(&id)?;
    Ok(container.git_review().lenses().delete(&id).await?)
}

/// Loads a user-picked rubric file from disk (`.md`, `.txt`, `.docx`, `.pdf`)
/// bounded by `MAX_LENS_RUBRIC_BYTES`.
#[tauri::command]
#[specta::specta]
pub async fn git_review_read_rubric_file(
    path: String,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    let file_path = std::path::Path::new(&path);
    lattice_core::shared::fs::confinement::reject_sensitive_path(
        file_path,
        Some(container.core.data_dir()),
    )
    .map_err(ApiError::from)?;
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(
        ext.as_deref(),
        Some("md" | "markdown" | "txt" | "docx" | "pdf")
    ) {
        return Err(ApiError::from(
            lattice_core::shared::error::AppError::InvalidInput(
                "Rubric files must be .md, .txt, .docx, or .pdf.".to_string(),
            ),
        ));
    }
    Ok(container
        .git_review()
        .lenses()
        .read_rubric_file(&path)
        .await?)
}
