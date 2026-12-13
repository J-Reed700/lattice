//! Discussions and comments, the comparison of two rounds, and the watch on a
//! review's repository.

use super::args;
use crate::features::git_review::discussions::Writer;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    AnchorDto, CommentKindDto, DiffOptionsDto, DiscussionDto, DiscussionStateDto, FileDiffDto,
    SuggestionEditDto,
};
use lattice_core::domain::git_review::{
    CommentBody, CommentId, CommentKind, DiffOptions, DiscussionId, Suggestion,
};
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::AppError;
use tauri::State;

fn parse_discussion(value: &str) -> Result<DiscussionId, AppError> {
    Ok(DiscussionId::parse(value)?)
}

fn parse_comment(value: &str) -> Result<CommentId, AppError> {
    Ok(CommentId::parse(value)?)
}

fn parse_comments(values: &[String]) -> Result<Vec<CommentId>, AppError> {
    values.iter().map(|value| parse_comment(value)).collect()
}

/// A comment's text as the domain keeps it: trimmed, not empty, not too long.
fn parse_body(value: &str) -> Result<CommentBody, AppError> {
    Ok(CommentBody::parse(value)?)
}

fn parse_suggestion(value: Option<String>) -> Result<Option<Suggestion>, AppError> {
    Ok(value.map(|value| Suggestion::parse(&value)).transpose()?)
}

/// The review's discussions with their comments, by file and line; one file's
/// when `path` is given.
#[tauri::command]
#[specta::specta]
pub async fn git_review_discussions(
    review_id: String,
    path: Option<String>,
    container: State<'_, Container>,
) -> Result<Vec<DiscussionDto>, ApiError> {
    let review = args::review_id(&review_id)?;
    let path = args::optional_path(path)?;
    Ok(container
        .git_review()
        .threads()
        .list(&review, path.as_ref())
        .await?)
}

/// Starts a discussion on the lines `anchor` names, in the review's latest
/// round. The user's comment is posted at once.
#[tauri::command]
#[specta::specta]
pub async fn git_review_add_discussion(
    review_id: String,
    anchor: AnchorDto,
    kind: CommentKindDto,
    body: String,
    suggestion: Option<String>,
    container: State<'_, Container>,
) -> Result<DiscussionDto, ApiError> {
    let review = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .threads()
        .add_discussion(
            &review,
            anchor,
            CommentKind::from(kind),
            parse_body(&body)?,
            parse_suggestion(suggestion)?,
            Writer::User,
        )
        .await?)
}

/// Replies in a discussion.
#[tauri::command]
#[specta::specta]
pub async fn git_review_add_comment(
    discussion_id: String,
    kind: CommentKindDto,
    body: String,
    suggestion: Option<String>,
    container: State<'_, Container>,
) -> Result<DiscussionDto, ApiError> {
    let discussion = parse_discussion(&discussion_id)?;
    Ok(container
        .git_review()
        .threads()
        .add_comment(
            &discussion,
            CommentKind::from(kind),
            parse_body(&body)?,
            parse_suggestion(suggestion)?,
            Writer::User,
        )
        .await?)
}

/// Changes a comment: what is left out stays. `suggestion` says whether to
/// keep the comment's suggestion, take it away or replace it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_edit_comment(
    comment_id: String,
    kind: Option<CommentKindDto>,
    body: Option<String>,
    suggestion: Option<SuggestionEditDto>,
    container: State<'_, Container>,
) -> Result<DiscussionDto, ApiError> {
    let comment = parse_comment(&comment_id)?;
    let body = body.map(|text| parse_body(&text)).transpose()?;
    let suggestion = suggestion
        .map(SuggestionEditDto::into_edit)
        .transpose()?
        .flatten();
    Ok(container
        .git_review()
        .threads()
        .edit_comment(&comment, kind.map(CommentKind::from), body, suggestion)
        .await?)
}

/// Deletes a comment; the last comment of a discussion takes the discussion
/// with it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_delete_comment(
    comment_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let comment = parse_comment(&comment_id)?;
    Ok(container
        .git_review()
        .threads()
        .delete_comment(&comment)
        .await?)
}

/// Resolves a discussion, or opens it again.
#[tauri::command]
#[specta::specta]
pub async fn git_review_set_discussion_state(
    discussion_id: String,
    state: DiscussionStateDto,
    container: State<'_, Container>,
) -> Result<DiscussionDto, ApiError> {
    let discussion = parse_discussion(&discussion_id)?;
    Ok(container
        .git_review()
        .threads()
        .set_state(&discussion, state.into())
        .await?)
}

/// Accepts the assistant's drafts into the user's record.
#[tauri::command]
#[specta::specta]
pub async fn git_review_accept_drafts(
    comment_ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let comments = parse_comments(&comment_ids)?;
    Ok(container
        .git_review()
        .threads()
        .accept_drafts(&comments)
        .await?)
}

/// Throws the assistant's drafts away.
#[tauri::command]
#[specta::specta]
pub async fn git_review_dismiss_drafts(
    comment_ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let comments = parse_comments(&comment_ids)?;
    Ok(container
        .git_review()
        .threads()
        .dismiss_drafts(&comments)
        .await?)
}

/// A file's version at the head of round `from_sequence` against its version
/// at the head of the latest round. Only rounds of commits can be compared.
#[tauri::command]
#[specta::specta]
pub async fn git_review_interdiff(
    review_id: String,
    path: String,
    from_sequence: u32,
    options: DiffOptionsDto,
    extended: bool,
    container: State<'_, Container>,
) -> Result<FileDiffDto, ApiError> {
    let review = args::review_id(&review_id)?;
    let path = args::repo_path(&path)?;
    Ok(container
        .git_review()
        .diffs()
        .interdiff(
            &review,
            &path,
            from_sequence,
            DiffOptions::from(options),
            extended,
        )
        .await?)
}

/// Starts watching the review's repository, so a change to what the review is
/// compared with is announced as `git-review://changed`. Each window that
/// calls it must call `git_review_unwatch` when it lets go.
#[tauri::command]
#[specta::specta]
pub async fn git_review_watch(
    review_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let review = args::review_id(&review_id)?;
    Ok(container.git_review().watcher().watch(&review).await?)
}

/// Lets go of a watch started by `git_review_watch`.
#[tauri::command]
#[specta::specta]
pub async fn git_review_unwatch(
    review_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let review = args::review_id(&review_id)?;
    container.git_review().watcher().unwatch(&review);
    Ok(())
}
