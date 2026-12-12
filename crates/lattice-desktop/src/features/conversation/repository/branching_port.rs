//! The branching port: the writes a conversation can branch with. Every copy
//! (a fork, a message tangent, a continuation) also carries over the state other
//! features keep for its source, so the port is built with the owner of that
//! state and cannot fork without it.
use super::ConversationRepository;
use crate::features::conversation::chat::ports::ConversationBranches;
use crate::features::conversation::code_tangent::CodeAnchor;
use crate::features::conversation::dto::ConversationDto;
use crate::features::conversation::tangent_dto::{
    CodeTangentSummaryDto, ConversationTangentDto, CreateTangentRequestDto,
};
use async_trait::async_trait;
use lattice_core::application::ports::ConversationCopies;
use lattice_core::domain::conversation::{Conversation, ConversationMessage, MessageRole};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

/// The conversation repository's branching, with the owner of the state a copy
/// keeps. Forks, message tangents and continuations call it inside the
/// transaction that writes the copy.
pub struct BranchRepository {
    pub(super) repository: ConversationRepository,
    pub(super) copies: Arc<dyn ConversationCopies>,
}

impl BranchRepository {
    pub fn new(db: Database, copies: Arc<dyn ConversationCopies>) -> Self {
        Self {
            repository: ConversationRepository::new(db),
            copies,
        }
    }
}

#[async_trait]
impl ConversationBranches for BranchRepository {
    async fn create_tangent(
        &self,
        request: CreateTangentRequestDto,
    ) -> Result<ConversationTangentDto> {
        BranchRepository::create_tangent(self, request).await
    }

    async fn list_tangents(&self, conversation_id: &str) -> Result<Vec<ConversationTangentDto>> {
        ConversationRepository::list_tangents(&self.repository, conversation_id).await
    }

    async fn promote_tangent(&self, conversation_id: &str) -> Result<()> {
        ConversationRepository::promote_tangent(&self.repository, conversation_id).await
    }

    async fn create_code_tangent(
        &self,
        parent_conversation_id: &str,
        anchor: &CodeAnchor,
    ) -> Result<ConversationTangentDto> {
        ConversationRepository::create_code_tangent(
            &self.repository,
            parent_conversation_id,
            anchor,
        )
        .await
    }

    async fn list_code_tangents(
        &self,
        root: &str,
        path: &str,
    ) -> Result<Vec<ConversationTangentDto>> {
        ConversationRepository::list_code_tangents(&self.repository, root, path).await
    }

    async fn code_tangent_summaries(&self, root: &str) -> Result<Vec<CodeTangentSummaryDto>> {
        ConversationRepository::code_tangent_summaries(&self.repository, root).await
    }

    async fn create_continuation(
        &self,
        conversation_id: &str,
        new_id: &str,
        new_title: &str,
        summary: &str,
        metadata: &str,
    ) -> Result<()> {
        BranchRepository::create_continuation(
            self,
            conversation_id,
            new_id,
            new_title,
            summary,
            metadata,
        )
        .await
    }

    async fn find_by_id(&self, id: &str) -> Result<Option<Conversation>> {
        ConversationRepository::find_by_id(&self.repository, id).await
    }

    async fn project_conversation(&self, conversation: &Conversation) -> Result<ConversationDto> {
        ConversationRepository::project_conversation(&self.repository, conversation).await
    }

    async fn truncate_after(
        &self,
        conversation_id: &str,
        message_id: &str,
        inclusive: bool,
    ) -> Result<u64> {
        ConversationRepository::truncate_after(
            &self.repository,
            conversation_id,
            message_id,
            inclusive,
        )
        .await
    }

    async fn get_messages(&self, conversation_id: &str) -> Result<Vec<ConversationMessage>> {
        ConversationRepository::get_messages(&self.repository, conversation_id).await
    }

    async fn fork(
        &self,
        conversation_id: &str,
        up_to_message_id: Option<&str>,
        new_id: &str,
        new_title: &str,
    ) -> Result<(String, u32)> {
        BranchRepository::fork(self, conversation_id, up_to_message_id, new_id, new_title).await
    }

    async fn take_last_user_turn(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, i64, Option<String>)>> {
        ConversationRepository::take_last_user_turn(&self.repository, conversation_id).await
    }

    async fn add_message_with_status(
        &self,
        conversation_id: &str,
        role: MessageRole,
        content: &str,
        tokens: i64,
        metadata: Option<&str>,
        status: &str,
    ) -> Result<ConversationMessage> {
        ConversationRepository::add_message_with_status(
            &self.repository,
            conversation_id,
            role,
            content,
            tokens,
            metadata,
            status,
        )
        .await
    }
}
