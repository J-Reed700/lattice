//! The command that makes a tutor chat. It sits here rather than in the learning
//! plugin because it answers with the conversation feature's projection, and one
//! feature does not reach into another.

use crate::features::conversation::commands::conversation_title;
use crate::features::conversation::dto::ConversationDto;
use crate::features::conversation::repository::ConversationRepository;
use crate::features::learning::tutor::{self, CreateTutorChatRequestDto};
use crate::interfaces::di::Container;
use lattice_core::shared::error::AppError;
use lattice_core::shared::ipc::ApiError;
use tauri::State;

#[cfg(test)]
mod tests;

/// Makes a tutor chat of a course, on one of its lessons when it is opened from
/// one, and returns it as every conversation list shows it. The title is held
/// to the rule a new conversation's title is. A refused chat is never made.
#[tauri::command]
#[specta::specta]
pub async fn create_tutor_chat(
    request: CreateTutorChatRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationDto, ApiError> {
    made(request, container.inner()).await
}

/// The tutor chat made from `request`, projected as the conversation lists show it.
async fn made(
    request: CreateTutorChatRequestDto,
    container: &Container,
) -> Result<ConversationDto, ApiError> {
    let title = conversation_title(container, &request.title)?;
    let id = tutor::create_tutor_chat(
        container.database(),
        &CreateTutorChatRequestDto { title, ..request },
    )
    .await?;
    let conversations = ConversationRepository::new(container.database().clone());
    let chat = conversations
        .find_by_id(&id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("The new tutor chat is gone: {id}")))?;
    Ok(conversations.project_conversation(&chat).await?)
}
