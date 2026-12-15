//! Opening a repository, listing refs and commits, and a review's life: make
//! it, read it, change what it compares, refresh it, rename it, finish it,
//! delete it.

use super::args;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    CommitSummaryDto, ComparisonSpecDto, GitRepositoryDto, GitReviewDto, GitReviewSummaryDto,
    RefSummaryDto, RefreshOutcomeDto, ReviewLensDto, ReviewStateDto,
};
use lattice_core::domain::git_review::{ComparisonSpec, ReviewLens};
use lattice_core::shared::ipc::ApiError;
use tauri::State;

/// Opens the repository containing `path`, and keeps it open for the commands
/// that follow.
#[tauri::command]
#[specta::specta]
pub async fn git_review_open_repository(
    path: String,
    container: State<'_, Container>,
) -> Result<GitRepositoryDto, ApiError> {
    Ok(container.git_review().open_repository(&path).await?)
}

/// Branches, remote branches and tags matching `query`, each counted against
/// the repository's default branch.
#[tauri::command]
#[specta::specta]
pub async fn git_review_list_refs(
    root: String,
    query: Option<String>,
    limit: Option<u32>,
    container: State<'_, Container>,
) -> Result<Vec<RefSummaryDto>, ApiError> {
    Ok(container
        .git_review()
        .list_refs(&root, query, limit)
        .await?)
}

/// Commits reachable from `head` and not from `exclude`, newest first; only
/// those touching `path` when given.
#[tauri::command]
#[specta::specta]
pub async fn git_review_list_commits(
    root: String,
    head: String,
    exclude: Option<String>,
    path: Option<String>,
    limit: Option<u32>,
    container: State<'_, Container>,
) -> Result<Vec<CommitSummaryDto>, ApiError> {
    let head = args::rev_spec(&head)?;
    let exclude = args::optional_rev(exclude)?;
    let path = args::optional_path(path)?;
    Ok(container
        .git_review()
        .list_commits(&root, head, exclude, path, limit)
        .await?)
}

/// Makes a review of `comparison` (Git repository, document, document
/// comparison, or Git-less folder), with its first round and optional review
/// lens. A title left out is made from the comparison.
#[tauri::command]
#[specta::specta]
pub async fn git_review_create(
    root: Option<String>,
    comparison: ComparisonSpecDto,
    title: Option<String>,
    lens: Option<ReviewLensDto>,
    container: State<'_, Container>,
) -> Result<GitReviewDto, ApiError> {
    let comparison = ComparisonSpec::try_from(comparison)?;
    let lens = lens.map(ReviewLens::try_from).transpose()?;
    Ok(container
        .git_review()
        .snapshots()
        .create(root.as_deref(), comparison, title, lens)
        .await?)
}

/// Reviews, most recently touched first; those of one repository when `root`
/// is given.
#[tauri::command]
#[specta::specta]
pub async fn git_review_list(
    root: Option<String>,
    container: State<'_, Container>,
) -> Result<Vec<GitReviewSummaryDto>, ApiError> {
    Ok(container.git_review().list(root.as_deref()).await?)
}

/// The review with its latest round, and whether the repository has moved on
/// from it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_get(
    review_id: String,
    container: State<'_, Container>,
) -> Result<GitReviewDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().get(&id).await?)
}

/// Changes what the review compares and makes a round of it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_comparison(
    review_id: String,
    comparison: ComparisonSpecDto,
    container: State<'_, Container>,
) -> Result<RefreshOutcomeDto, ApiError> {
    let id = args::review_id(&review_id)?;
    let comparison = ComparisonSpec::try_from(comparison)?;
    Ok(container
        .git_review()
        .snapshots()
        .set_comparison(&id, comparison)
        .await?)
}

/// Makes the next round when what the review shows has changed, moving every
/// discussion with it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_refresh(
    review_id: String,
    container: State<'_, Container>,
) -> Result<RefreshOutcomeDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().snapshots().refresh(&id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn git_review_rename(
    review_id: String,
    title: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().rename(&id, &title).await?)
}

/// Marks the review done, or open again.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_state(
    review_id: String,
    state: ReviewStateDto,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .set_state(&id, args::review_state(state))
        .await?)
}

/// Deletes the review with its rounds, discussions and marks. Its
/// conversations are deleted too when asked; otherwise they stay as threads
/// of the folder.
#[tauri::command]
#[specta::specta]
pub async fn git_review_delete(
    review_id: String,
    with_conversations: bool,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .delete(container.inner(), &id, with_conversations)
        .await?)
}
