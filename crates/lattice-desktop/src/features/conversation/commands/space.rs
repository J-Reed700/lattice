//! Creating a conversation space.

use crate::features::conversation::space_dto::{
    validate_space_preferences_not_journal, ConversationSpaceDto, CreateConversationSpaceRequestDto,
};
use crate::interfaces::di::container::Container;
use lattice_core::shared::error::{AppError, Result};

pub async fn create_conversation_space_impl(
    container: &Container,
    request: CreateConversationSpaceRequestDto,
) -> Result<ConversationSpaceDto> {
    if request.name.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Space name cannot be empty".to_string(),
        ));
    }
    validate_space_preferences_not_journal(
        request.tool_preferences_json.as_deref(),
        "Conversation space",
    )?;

    let trimmed_name = request.name.trim().to_string();
    let request = CreateConversationSpaceRequestDto {
        name: trimmed_name,
        ..request
    };

    crate::features::conversation::space_repository::ConversationSpaceRepository::new(
        container.database().clone(),
    )
    .create(request)
    .await
}
