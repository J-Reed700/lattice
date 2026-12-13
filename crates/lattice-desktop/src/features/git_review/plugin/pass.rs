//! Review with AI on a change too large for one chat turn: asking for it, and
//! cancelling it (design §10.9).

use super::args;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{AiPassDto, FilterDto};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::shared::ipc::ApiError;
use tauri::State;

/// Asks for a review with AI of the files `filter` shows. A change that fits
/// one turn starts nothing: the answer says so, and the page sends the message
/// `git_review_compose_ai_pass` composes. A larger change is queued as a
/// background pass, which writes drafts for `conversation_id` (a chat about
/// this review) as it reads, and reports on `jobs://status`. `verify` (on when
/// left out) has a second model call check each draft before it is written.
#[tauri::command]
#[specta::specta]
pub async fn git_review_start_ai_pass(
    review_id: String,
    filter: FilterDto,
    conversation_id: String,
    verify: Option<bool>,
    container: State<'_, Container>,
) -> Result<AiPassDto, ApiError> {
    let review = args::review_id(&review_id)?;
    let filter = Filter::try_from(filter)?;
    Ok(container
        .git_review()
        .pass()
        .start(&review, &filter, &conversation_id, verify.unwrap_or(true))
        .await?)
}

/// Cancels a background review. The drafts it has written stay.
#[tauri::command]
#[specta::specta]
pub async fn git_review_cancel_ai_pass(
    job_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    Ok(container.git_review().pass().cancel(&job_id).await?)
}
