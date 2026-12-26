//! Adapts desktop composition to the explicit chat workflow contracts.
use crate::features::conversation::chat::ports::*;
use crate::features::conversation::repository::{BranchRepository, ConversationRepository};
use crate::features::explorer::prompt::ExplorerTurn as FolderTurn;
use crate::features::function_calling::{FunctionExecutorTrait, FunctionRegistryTrait};
use crate::features::git_review::turn::ReviewTurn;
use crate::features::learning::repository::LearningRepository;
use crate::features::learning::tutor::CourseTurn;
use crate::features::web::services::web::WebService;
use crate::interfaces::di::Container;
use async_trait::async_trait;
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult, ToolDefinition};
use lattice_core::application::contracts::turn_focus::TurnFocus;
use lattice_core::application::contracts::web::FetchUrlContentOutput;
use lattice_core::application::ports::llm_port::{
    ModelRequirements, OptionalLlmLoader, PinnedModel,
};
use lattice_core::application::ports::{EmbeddingPort, LLMPort};
use lattice_core::application::services::model_contract::kept::{KeptNames, TurnNames};
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::error::Result;
use std::sync::Arc;
use tracing::warn;

#[async_trait]
impl ChatModels for Container {
    async fn chat_llm_for(
        &self,
        conversation_id: &str,
        request_override: Option<&ModelRef>,
        requirements: ModelRequirements,
    ) -> Result<PinnedModel> {
        Container::chat_llm_for(self, conversation_id, request_override, requirements).await
    }
    async fn learning_llm(&self, requirements: ModelRequirements) -> Result<PinnedModel> {
        Container::learning_llm(self, requirements).await
    }
    async fn default_chat_llm(&self) -> Result<Arc<dyn LLMPort>> {
        Container::default_chat_llm(self).await
    }
    async fn get_or_load_router_llm(&self) -> Result<Arc<dyn LLMPort>> {
        Container::get_or_load_router_llm(self).await
    }
    async fn get_or_load_utility_llm(&self) -> Result<Option<Arc<dyn LLMPort>>> {
        Container::get_or_load_utility_llm(self).await
    }
    async fn unprompted_llm(&self) -> Result<Option<Arc<dyn LLMPort>>> {
        Container::unprompted_llm(self).await
    }
    fn utility_llm_loader(&self) -> OptionalLlmLoader {
        Container::utility_llm_loader(self)
    }
    async fn get_or_load_embedding(&self) -> Result<Arc<dyn EmbeddingPort>> {
        Container::get_or_load_embedding(self).await
    }
}

#[async_trait]
impl ChatStorage for Container {
    fn conversation_service(
        &self,
    ) -> Arc<dyn crate::features::conversation::ConversationServiceTrait> {
        Container::conversation_service(self)
    }
    fn conversation_history(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::ConversationHistoryPort> {
        Container::conversation_history(self)
    }
    fn conversation_context(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::conversation_context::ConversationContextPort>
    {
        Container::conversation_context(self)
    }
    fn document_scope(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::document_scope::DocumentScopePort> {
        Container::document_scope(self)
    }
    fn document_repository(&self) -> Arc<dyn lattice_core::application::ports::DocumentRepository> {
        Container::document_repository(self)
    }
    fn chunk_repository(&self) -> Arc<dyn lattice_core::application::ports::ChunkRepositoryPort> {
        Container::chunk_repository(self)
    }
    fn chat_records(&self) -> Arc<dyn ChatRecords> {
        Arc::new(ConversationRepository::new(self.database().clone()))
    }

    async fn ensure_page_snapshot(&self, conversation_id: &str, url: &str) {
        if let Err(error) = self
            .web_page_snapshots()
            .ensure_queued(conversation_id, url, false)
            .await
        {
            warn!(%error, url, "Could not queue a frozen copy of a cited page");
        }
    }
    fn conversation_memory(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::conversation_memory::ConversationMemoryPort>
    {
        Container::conversation_memory(self)
    }
    fn hub_spoke_trigger(&self) -> Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort> {
        Container::hub_spoke_trigger(self)
    }
    fn chat_images(&self) -> Arc<dyn lattice_core::application::ports::ChatImagesPort> {
        Container::chat_images(self)
    }
    fn compaction_slots(&self) -> Arc<crate::features::conversation::memory::CompactionSlots> {
        Container::compaction_slots(self)
    }
    fn handoffs_in_flight(&self) -> Arc<crate::features::conversation::handoff::HandoffsInFlight> {
        Container::handoffs_in_flight(self)
    }
    /// Every fork, tangent and continuation goes through here, so a copy of a
    /// course tangent keeps its registration with Learning.
    fn conversation_branches(&self) -> Arc<dyn ConversationBranches> {
        Arc::new(BranchRepository::new(
            self.database().clone(),
            LearningRepository::tangent_copies(),
        ))
    }
    fn chat_starter_cache(&self) -> Arc<dyn ChatStarterCache> {
        Arc::new(
            lattice_chat::conversation::starters_repository::ChatStarterCacheRepository::new(
                self.database().clone(),
            ),
        )
    }
    fn kept_names(&self) -> Arc<KeptNames> {
        Container::kept_names(self)
    }
    async fn turn_source(
        &self,
        conversation_id: &str,
        focus: &TurnFocus,
        names: Arc<TurnNames>,
    ) -> Result<Option<TurnSource>> {
        // A tangent on code is about the lines it was asked on, whatever file
        // Explorer has open now, so its own focus replaces the screen's.
        let anchored = ConversationRepository::new(self.database().clone())
            .code_tangent_focus(conversation_id)
            .await?;
        let folder = FolderTurn::resolve(
            self.database(),
            self.folder_index().map(Arc::as_ref),
            conversation_id,
            anchored.as_ref().or(focus.explorer.as_ref()),
            Arc::clone(&names),
        )
        .await?;
        let folder: Option<TurnSource> = folder.map(|folder| Arc::new(folder) as TurnSource);
        // A conversation bound to a review reads the review beside its folder:
        // the review's turn decorates the folder's. A review whose folder has
        // gone, or that was deleted, gives no review turn, and the conversation
        // runs as the folder's thread or a plain chat.
        let review = ReviewTurn::resolve(
            self.git_review(),
            conversation_id,
            focus.git_review.as_ref(),
            Arc::clone(&names),
            folder.clone(),
        )
        .await?;
        if let Some(review) = review {
            return Ok(Some(Arc::new(review)));
        }
        if folder.is_some() {
            return Ok(folder);
        }
        let container = self.clone();
        let course = CourseTurn::resolve(
            self.database(),
            self.course_indexes().cloned(),
            conversation_id,
            Arc::new(move || container.sync_workspace_notes_to_vault()),
            names,
        )
        .await?;
        Ok(course.map(|turn| Arc::new(turn) as TurnSource))
    }
}

/// The function registry and executor as one tool surface.
struct RegisteredTools {
    registry: Arc<dyn FunctionRegistryTrait>,
    executor: Arc<dyn FunctionExecutorTrait>,
}

#[async_trait]
impl ChatTools for RegisteredTools {
    fn list_tools(&self) -> Vec<ToolDefinition> {
        self.registry.list_tools()
    }
    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult> {
        self.executor.execute(call).await
    }
    fn record_call(&self, name: &str) {
        self.registry.record_call(name);
    }
}

/// The web service as the reader of pages a chat asks for.
struct WebPages(Arc<WebService>);

#[async_trait]
impl PageReader for WebPages {
    async fn read_page(&self, url: &str) -> Result<FetchUrlContentOutput> {
        self.0.read_page(url).await.map(|read| read.output)
    }
}

#[async_trait]
impl ChatRetrieval for Container {
    fn tools(&self) -> Arc<dyn ChatTools> {
        Arc::new(RegisteredTools {
            registry: Arc::clone(Container::function_registry(self)),
            executor: Arc::clone(Container::function_executor(self)),
        })
    }
    fn library_search(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::hybrid_search::HybridSearchTrait> {
        Container::hybrid_search_use_case(self)
    }
    fn page_reader(&self) -> Arc<dyn PageReader> {
        Arc::new(WebPages(Container::web_service(self)))
    }
    async fn summary_search(
        &self,
    ) -> Option<Arc<dyn lattice_core::application::ports::summary_search::SummarySearchPort>> {
        Container::summary_search(self).await.map(|search| {
            search as Arc<dyn lattice_core::application::ports::summary_search::SummarySearchPort>
        })
    }
    fn planner_health(&self) -> Arc<crate::features::conversation::chat::retrieval::PlannerHealth> {
        Arc::clone(self.ai.planner_health())
    }

    fn query_interpreter(
        &self,
        llm: Arc<dyn LLMPort>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Arc<dyn lattice_core::application::ports::query_interpreter::QueryInterpreter> {
        Arc::new(crate::features::search::hyde::HyDEService::new(llm).with_cancellation(cancel))
    }
}

#[async_trait]
impl ChatPolicy for Container {
    async fn settings(&self) -> Result<SettingsDto> {
        self.get_settings_use_case().execute().await
    }
    async fn validate_message(&self, message: &str) -> Result<String> {
        self.security_context()
            .input_validator()
            .validate_chat_message(message)
    }
    async fn create_conversation(
        &self,
        request: crate::features::conversation::dto::CreateConversationRequestDto,
    ) -> Result<crate::features::conversation::dto::CreateConversationResponseDto> {
        self.create_conversation_use_case().execute(request).await
    }
    async fn compact_for_turn(
        &self,
        id: &str,
        llm: Arc<dyn LLMPort>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        crate::features::conversation::compaction::compact_for_turn(self, id, llm, cancel).await
    }
    fn consolidate_after_turn(
        &self,
        id: String,
        summary_refold: Option<lattice_core::domain::conversation::memory::SummaryRefold>,
    ) {
        crate::features::conversation::compaction::consolidate_after_turn(
            self.share(),
            id,
            summary_refold,
        );
    }
    async fn delete_conversation(&self, conversation_id: &str) -> Result<()> {
        // A turn already generating for this conversation should not continue
        // producing work after the user deletes it. Vector indexing is a
        // separate detached task; its final write checks the source rows
        // atomically.
        self.turn_cancellation()
            .request_cancel(conversation_id, None);

        // A file attached to a chat exists only for that chat: deleting through
        // the document use case is what also drops its vectors and releases
        // its library blob. A failure is logged and does not block the delete
        // the user asked for: the startup sweep collects whatever is left.
        delete_conversation_attachments(self, conversation_id).await;
        // The pictures' files before the rows that name them go with the
        // conversation. A failure is logged and the delete goes ahead; the
        // delete records the files left, and the startup sweep removes them.
        if let Err(error) = Container::chat_images(self)
            .release_conversation(conversation_id)
            .await
        {
            warn!(%error, "Could not release a deleted conversation's pictures");
        }

        self.conversation_service()
            .delete_conversation(conversation_id)
            .await?;
        // Its snapshot rows went with it (cascade), recorded as let go of;
        // their files go now.
        self.web_page_snapshots()
            .sweep_in_background("conversation deleted");

        Ok(())
    }
}

/// Delete every document this conversation owns.
///
/// Never fails the caller: a document that resists deletion is worth a log
/// line, not a conversation the user cannot remove.
async fn delete_conversation_attachments(container: &Container, conversation_id: &str) {
    let scope = container.document_scope();
    let attachments = match scope.documents_owned_by_conversation(conversation_id).await {
        Ok(ids) => ids,
        Err(error) => {
            warn!(%error, conversation_id, "Could not list this conversation's attachments");
            return;
        }
    };
    if attachments.is_empty() {
        return;
    }

    let delete_document = container.delete_document_use_case();
    let mut deleted = 0usize;
    for document_id in &attachments {
        match delete_document.execute(document_id.clone()).await {
            Ok(_) => deleted += 1,
            Err(error) => {
                warn!(%error, conversation_id, document_id, "Could not delete an attachment")
            }
        }
    }
    tracing::info!(
        conversation_id,
        owned = attachments.len(),
        deleted,
        "Deleted the conversation's attachments"
    );
}

impl ChatJobs for Container {
    fn jobs(&self) -> Arc<lattice_core::shared::runtime::jobs::JobRuntime> {
        Arc::clone(Container::jobs(self))
    }
    fn research_waiters(&self) -> Arc<crate::features::conversation::chat::ResearchWaiters> {
        Arc::clone(&self.runtime().research_waiters)
    }
    fn background(&self) -> Arc<lattice_core::shared::runtime::background::BackgroundTasks> {
        Arc::clone(self.core.background())
    }
}

impl ChatCancellation for Container {
    fn turn_cancellation(
        &self,
    ) -> Arc<crate::features::conversation::chat::cancellation::TurnCancellationRegistry> {
        Arc::clone(&self.runtime().turn_cancellation)
    }
}

impl ChatRuntime for Container {
    fn share(&self) -> Arc<dyn ChatRuntime> {
        Arc::new(self.clone())
    }
}

#[cfg(test)]
mod branch_tests;
