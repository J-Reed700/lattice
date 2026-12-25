//! Transport-independent conversation read queries over [`ChatRuntime`].

use crate::conversation::chat::ports::ChatRuntime;
use lattice_core::domain::conversation::Conversation;
use lattice_core::shared::error::Result;

pub async fn list_conversations_impl(
    runtime: &dyn ChatRuntime,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<Conversation>> {
    let service = runtime.conversation_service();
    service.list_conversations(limit, offset).await
}

pub async fn get_conversation_impl(
    runtime: &dyn ChatRuntime,
    conversation_id: String,
) -> Result<Option<Conversation>> {
    let service = runtime.conversation_service();
    let aggregate = service.get_conversation(&conversation_id).await?;

    Ok(aggregate.map(|agg| Conversation {
        id: agg.id().clone(),
        title: agg.title().to_string(),
        model_choice: agg.model_choice().clone(),
        system_prompt: agg.system_prompt().map(|s| s.to_string()),
        created_at: agg.created_at(),
        updated_at: agg.updated_at(),
        message_count: agg.message_count(),
        total_tokens: agg.total_tokens(),
    }))
}
