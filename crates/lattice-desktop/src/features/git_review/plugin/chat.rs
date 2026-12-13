//! A review and its chat: binding a conversation to the review, handing the
//! comments to an agent, exporting them, and the message "Review with AI"
//! sends.

use super::args;
use crate::features::git_review::handoff::HandoffScope;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{FilterDto, HandoffDto, HandoffScopeDto};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::CommentId;
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::AppError;
use tauri::State;

fn parse_comments(values: &[String]) -> Result<Vec<CommentId>, AppError> {
    values
        .iter()
        .map(|value| CommentId::parse(value).map_err(AppError::from))
        .collect()
}

/// Makes the conversation a chat about the review. The conversation must
/// already be an Explorer thread of the review's folder.
#[tauri::command]
#[specta::specta]
pub async fn git_review_bind_conversation(
    conversation_id: String,
    review_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let review = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .handoff()
        .bind_conversation(&conversation_id, &review)
        .await?)
}

/// The message "Send to chat" puts in the composer, and the comments it
/// carries.
#[tauri::command]
#[specta::specta]
pub async fn git_review_compose_handoff(
    review_id: String,
    scope: HandoffScopeDto,
    container: State<'_, Container>,
) -> Result<HandoffDto, ApiError> {
    let review = args::review_id(&review_id)?;
    let scope = HandoffScope::try_from(scope)?;
    Ok(container
        .git_review()
        .handoff()
        .compose_handoff(&review, &scope)
        .await?)
}

/// Records that these comments went to a chat, so the next handoff leaves
/// them out.
#[tauri::command]
#[specta::specta]
pub async fn git_review_mark_sent(
    comment_ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let comments = parse_comments(&comment_ids)?;
    Ok(container
        .git_review()
        .handoff()
        .mark_sent(&comments)
        .await?)
}

/// The message "Review with AI" sends in the review's chat, for the files
/// `filter` shows.
#[tauri::command]
#[specta::specta]
pub async fn git_review_compose_ai_pass(
    review_id: String,
    filter: FilterDto,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    let review = args::review_id(&review_id)?;
    let filter = Filter::try_from(filter)?;
    Ok(container
        .git_review()
        .handoff()
        .compose_ai_pass(&review, &filter)
        .await?)
}

/// The review's comments as a Markdown document.
#[tauri::command]
#[specta::specta]
pub async fn git_review_export_markdown(
    review_id: String,
    scope: HandoffScopeDto,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    let review = args::review_id(&review_id)?;
    let scope = HandoffScope::try_from(scope)?;
    Ok(container
        .git_review()
        .handoff()
        .export_markdown(&review, &scope)
        .await?)
}
