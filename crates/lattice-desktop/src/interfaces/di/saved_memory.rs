//! Lets chats find a memory saved on the Memory page by its meaning, as they do
//! one saved in a chat.
use super::Container;
use crate::features::conversation::chat::index_memory_note;
use crate::infrastructure::persistence::repositories::memory_ledger;
use std::sync::Arc;
use tracing::warn;

impl Container {
    /// Embeds the words `item_id` rests on, in the background. The memory is
    /// saved either way: until this is done, chats find it by its words alone.
    pub async fn index_saved_memory(&self, item_id: &str) {
        let item = match memory_ledger::get_detail(self.database(), item_id).await {
            Ok(detail) => detail.item,
            Err(error) => {
                warn!(%error, item_id, "Could not read the saved memory to index it");
                return;
            }
        };
        let Some(evidence) = item.evidence.into_iter().next() else {
            return;
        };
        if let Some(text) = evidence.text {
            index_memory_note(
                Arc::new(self.clone()),
                item.conversation_id,
                evidence.message_id,
                text,
            );
        }
    }
}
