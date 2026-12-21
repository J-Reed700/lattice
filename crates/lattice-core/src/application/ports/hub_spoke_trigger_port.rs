//! Port notifying the Memory Hub spoke uplink and memory-forwarding subsystem
//! when documents are filed into spaces or memories are saved locally.
//!
//! Lives in `lattice-core` so `features::conversation` never imports
//! `features::hub` (preserving the zero `feature-edge` boundary).

use async_trait::async_trait;

/// Which user-initiated revision happened on a local memory item so a spoke
/// can forward the matching `revise` call to the Memory Hub when applicable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryRevisionForwardKind {
    Correct,
    Forget,
    Verify,
}

#[async_trait]
pub trait HubSpokeTriggerPort: Send + Sync {
    /// Called after one or more documents are assigned to `space_id`.
    /// Best-effort: implementations enqueue durable `hub.uplink` jobs when
    /// running as a spoke with `space_id` enabled for auto-push.
    async fn on_documents_assigned_to_space(&self, space_id: &str, document_ids: &[String]);

    /// Called after a memory item is committed locally.
    /// Best-effort: implementations enqueue a durable `hub.memory_forward` job
    /// when running as a spoke with `memory_forwarding = ProposeToHub`.
    async fn on_memory_committed(&self, memory_item_id: &str);

    /// Called after a batch of memory items is committed locally (e.g. from
    /// background extraction/compaction), strictly after the DB write
    /// transaction has committed.
    async fn on_memory_items_committed(&self, memory_item_ids: &[String]) {
        for memory_item_id in memory_item_ids {
            self.on_memory_committed(memory_item_id).await;
        }
    }

    /// Called after a local memory item is corrected, forgotten, or verified.
    /// Best-effort: implementations forward a durable `revise` job when the
    /// target links to a remote hub memory (or fall back to `remember` on a
    /// local correction when unlinked).
    async fn on_memory_revised(
        &self,
        target_memory_id: &str,
        kind: MemoryRevisionForwardKind,
        replacement_memory_id: Option<&str>,
        replacement_text: Option<&str>,
    ) {
        let _ = (
            target_memory_id,
            kind,
            replacement_memory_id,
            replacement_text,
        );
    }
}

/// Default no-op trigger used before the spoke trigger is wired (and in tests).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHubSpokeTrigger;

#[async_trait]
impl HubSpokeTriggerPort for NoopHubSpokeTrigger {
    async fn on_documents_assigned_to_space(&self, _space_id: &str, _document_ids: &[String]) {}

    async fn on_memory_committed(&self, _memory_item_id: &str) {}
}
