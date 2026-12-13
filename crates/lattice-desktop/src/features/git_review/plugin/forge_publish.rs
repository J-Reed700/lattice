//! Publishing to a review's code host (design §11.7, §11.10). Every command
//! here is an act of the person in the page; nothing the model can call
//! reaches any of them.

use super::args;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    CommentDto, DiscussionDto, PublishModeDto, ReviewVerdictDto, SubmitOutcomeDto, TimelineItemDto,
};
use lattice_core::domain::git_review::{CommentId, DiscussionId, PublishState};
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::AppError;
use tauri::State;

fn parse_comment(value: &str) -> Result<CommentId, AppError> {
    Ok(CommentId::parse(value)?)
}

fn parse_comments(values: &[String]) -> Result<Vec<CommentId>, AppError> {
    values.iter().map(|value| parse_comment(value)).collect()
}

/// Puts comments into the review being built (`pending`), or keeps them here
/// (`local`). Nothing is sent.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_publish_mode(
    comment_ids: Vec<String>,
    mode: PublishModeDto,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let comments = parse_comments(&comment_ids)?;
    Ok(container
        .git_review()
        .forge()
        .publish()
        .set_publish_mode(&comments, PublishState::from(mode))
        .await?)
}

/// Posts one comment to the host now. `as_file` posts a comment that can't
/// be placed at its lines as a comment on its file.
#[tauri::command]
#[specta::specta]
pub async fn git_review_comment_now(
    comment_id: String,
    as_file: Option<bool>,
    container: State<'_, Container>,
) -> Result<CommentDto, ApiError> {
    let comment = parse_comment(&comment_id)?;
    Ok(container
        .git_review()
        .forge()
        .publish()
        .comment_now(&comment, as_file.unwrap_or(false))
        .await?)
}

/// Sends the review being built: its pending comments, `body` as its
/// summary and `verdict`. Comments named in `file_comment_ids` are posted as
/// comments on their files.
#[tauri::command]
#[specta::specta]
pub async fn git_review_submit_forge_review(
    review_id: String,
    body: String,
    verdict: ReviewVerdictDto,
    file_comment_ids: Option<Vec<String>>,
    container: State<'_, Container>,
) -> Result<SubmitOutcomeDto, ApiError> {
    let id = args::review_id(&review_id)?;
    let as_file = parse_comments(&file_comment_ids.unwrap_or_default())?;
    Ok(container
        .git_review()
        .forge()
        .publish()
        .submit_review(&id, &body, verdict.into(), &as_file)
        .await?)
}

/// Resolves a thread on the host, or opens it again.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_forge_resolved(
    discussion_id: String,
    resolved: bool,
    container: State<'_, Container>,
) -> Result<DiscussionDto, ApiError> {
    let discussion = DiscussionId::parse(&discussion_id).map_err(AppError::from)?;
    Ok(container
        .git_review()
        .forge()
        .publish()
        .set_resolved(&discussion, resolved)
        .await?)
}

/// Comments on the change request as a whole.
#[tauri::command]
#[specta::specta]
pub async fn git_review_post_timeline_comment(
    review_id: String,
    body: String,
    container: State<'_, Container>,
) -> Result<TimelineItemDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .forge()
        .publish()
        .post_timeline_comment(&id, &body)
        .await?)
}
