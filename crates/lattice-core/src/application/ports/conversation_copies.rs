//! State a conversation's copy keeps, owned by the feature that owns the state.

use crate::shared::error::Result;
use crate::shared::persistence::WriteTx;
use async_trait::async_trait;

/// Per-conversation state kept outside the conversation's own tables that a
/// copy of the conversation carries over.
#[async_trait]
pub trait ConversationCopies: Send + Sync {
    /// Gives `copy_id` the state `source_id` has, in the transaction that
    /// writes the copy. `inherited_messages` is how many messages the copy
    /// opens with: the ones it took from `source_id`, or the summary standing
    /// in for them. An error rolls the copy back.
    async fn keep(
        &self,
        tx: &mut WriteTx,
        source_id: &str,
        copy_id: &str,
        inherited_messages: u32,
    ) -> Result<()>;
}

/// Keeps nothing for a copy: for tests that make no copies, or whose
/// conversations no other feature has state for.
#[cfg(any(test, feature = "test-support"))]
pub struct NothingKept;

#[cfg(any(test, feature = "test-support"))]
#[async_trait]
impl ConversationCopies for NothingKept {
    async fn keep(
        &self,
        _tx: &mut WriteTx,
        _source_id: &str,
        _copy_id: &str,
        _inherited_messages: u32,
    ) -> Result<()> {
        Ok(())
    }
}
