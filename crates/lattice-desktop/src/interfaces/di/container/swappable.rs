//! Swappable composition-root cells and database adapters used by [`super::Container`].
//!
//! These small interior-mutable cells let tests and standalone eval harnesses
//! swap implementations (such as the embedding server starter or the hub-spoke
//! trigger) after the container has been constructed, without propagating
//! cross-feature dependencies or holding reference cycles back to `Container`.

use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

pub(super) struct SwappableHubSpokeTrigger {
    inner: std::sync::RwLock<Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>>,
}

impl Default for SwappableHubSpokeTrigger {
    fn default() -> Self {
        Self {
            inner: std::sync::RwLock::new(Arc::new(
                lattice_core::application::ports::NoopHubSpokeTrigger,
            )),
        }
    }
}

impl SwappableHubSpokeTrigger {
    pub(super) fn current(&self) -> Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort> {
        match self.inner.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    pub(super) fn replace(
        &self,
        trigger: Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>,
    ) {
        match self.inner.write() {
            Ok(mut guard) => *guard = trigger,
            Err(poisoned) => *poisoned.into_inner() = trigger,
        }
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::HubSpokeTriggerPort for SwappableHubSpokeTrigger {
    async fn on_documents_assigned_to_space(&self, space_id: &str, document_ids: &[String]) {
        self.current()
            .on_documents_assigned_to_space(space_id, document_ids)
            .await;
    }

    async fn on_memory_committed(&self, memory_item_id: &str) {
        self.current().on_memory_committed(memory_item_id).await;
    }

    async fn on_memory_items_committed(&self, memory_item_ids: &[String]) {
        self.current()
            .on_memory_items_committed(memory_item_ids)
            .await;
    }

    async fn on_memory_revised(
        &self,
        target_memory_id: &str,
        kind: lattice_core::application::ports::MemoryRevisionForwardKind,
        replacement_memory_id: Option<&str>,
        replacement_text: Option<&str>,
    ) {
        self.current()
            .on_memory_revised(
                target_memory_id,
                kind,
                replacement_memory_id,
                replacement_text,
            )
            .await;
    }
}

pub(super) struct SwappableEmbeddingStarter {
    inner:
        std::sync::RwLock<Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>>,
}

impl SwappableEmbeddingStarter {
    pub(super) fn new(
        starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    ) -> Self {
        Self {
            inner: std::sync::RwLock::new(starter),
        }
    }

    fn current(&self) -> Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter> {
        match self.inner.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    pub(super) fn replace(
        &self,
        starter: Arc<dyn crate::features::embedding::llama_cpp::EmbeddingServerStarter>,
    ) {
        match self.inner.write() {
            Ok(mut guard) => *guard = starter,
            Err(poisoned) => *poisoned.into_inner() = starter,
        }
    }
}

#[async_trait::async_trait]
impl crate::features::embedding::llama_cpp::EmbeddingServerStarter for SwappableEmbeddingStarter {
    async fn header(
        &self,
        gguf: &std::path::Path,
    ) -> Option<crate::features::embedding::llama_cpp::EmbeddingHeader> {
        let starter = self.current();
        starter.header(gguf).await
    }

    async fn accelerated(&self) -> bool {
        let starter = self.current();
        starter.accelerated().await
    }

    async fn start(
        &self,
        launch: &crate::features::embedding::llama_cpp::EmbeddingLaunch,
    ) -> Result<Arc<crate::infrastructure::llama_server::RunningLlamaServer>> {
        let starter = self.current();
        starter.start(launch).await
    }
}

pub(super) struct ContainerVaultNoteDocuments(pub(super) Database);

#[async_trait::async_trait]
impl crate::features::indexing::note_index_sink::VaultNoteDocumentRepo
    for ContainerVaultNoteDocuments
{
    async fn find_document_id(&self, note_id: &str) -> Result<Option<String>> {
        crate::features::vault::repository::find_note_document_id(&self.0, note_id).await
    }

    async fn upsert_document_id(&self, note_id: &str, document_id: &str) -> Result<()> {
        crate::features::vault::repository::upsert_note_document_id(&self.0, note_id, document_id)
            .await
    }

    async fn delete_mapping(&self, note_id: &str) -> Result<()> {
        crate::features::vault::repository::delete_note_document_mapping(&self.0, note_id).await
    }
}
