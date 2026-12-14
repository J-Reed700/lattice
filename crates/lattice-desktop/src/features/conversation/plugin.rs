//! Conversation Plugin - Thin Tauri wrappers over conversation command implementations.

use crate::features::conversation::branching_dto::{
    ContinueInNewConversationRequestDto, ContinueInNewConversationResponseDto,
    ForkConversationRequestDto, ForkConversationResponseDto, TruncateConversationAfterRequestDto,
    TruncateConversationAfterResponseDto,
};
use crate::features::conversation::chat::{ChatResponse, ToolPreferences};
use crate::features::conversation::dto::{
    CompactConversationRequestDto, CompactConversationResponseDto, ConversationDto,
    CreateConversationRequestDto, CreateConversationResponseDto, DeleteConversationRequestDto,
    DeleteConversationResponseDto, GetConversationMessagesRequestDto,
    GetConversationMessagesResponseDto, GetConversationRequestDto, GetConversationResponseDto,
    ListConversationsQuery, ListConversationsResponseDto, RenameConversationRequestDto,
    RenameConversationResponseDto,
};
use crate::features::conversation::message_bookmark_dto::{
    BookmarkConversationMessageRequestDto, DeleteConversationMessageRequestDto,
    ListMessageBookmarksQueryDto, ListMessageBookmarksResponseDto,
    UnbookmarkConversationMessageRequestDto,
};
use crate::features::conversation::plugin_impl as conversation_impl;
use crate::features::conversation::space_dto::{
    AddConversationToJournalRequestDto, ArchiveConversationJournalRequestDto,
    ArchiveConversationSpaceRequestDto, ConversationJournalDto, ConversationSpaceDto,
    ConversationSpaceMemberDto, CreateConversationJournalRequestDto,
    CreateConversationSpaceRequestDto, DeleteConversationJournalRequestDto,
    ListConversationsExplorerQueryDto, ListJournalConversationsQueryDto,
    MoveConversationToSpaceRequestDto, RemoveConversationFromJournalRequestDto,
    RemoveConversationSpaceMemberRequestDto, SetConversationStateRequestDto,
    SetJournalEntryPinnedRequestDto, UpdateConversationJournalRequestDto,
    UpdateConversationSpaceRequestDto, UpsertConversationSpaceMemberRequestDto,
};
use crate::features::conversation::starters_dto::ChatStartersDto;
use crate::features::conversation::tangent_dto::{
    CodeTangentSummaryDto, ConversationTangentDto, CreateCodeTangentRequestDto,
    CreateTangentRequestDto, ListCodeTangentSummariesRequestDto, ListCodeTangentsRequestDto,
};
use crate::interfaces::di::Container;
use lattice_core::domain::conversation::ChatModelChoice;
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::ipc::ApiError;
use tauri::State;

use crate::features::conversation::chat::ports::ChatRuntime;
pub use crate::features::conversation::plugin_impl::{
    ConversationLinkedDocumentDto, ConversationWebSourceDto, DocumentSpaceMembershipDto,
    JournalSynthesisDto, SpaceDocumentDto, StartJournalSynthesisRequestDto,
    SynthesizeJournalEntriesRequestDto, SynthesizeJournalEntriesResponseDto,
};

mod registration;

pub use registration::init;

#[tauri::command]
#[specta::specta]
pub async fn create_conversation(
    request: CreateConversationRequestDto,
    container: State<'_, Container>,
) -> Result<CreateConversationResponseDto, ApiError> {
    conversation_impl::create_conversation_impl(request, container.inner()).await
}

/// Choose the model this chat is answered by, or `Default` to follow the
/// Settings default. Refused with the cause and fix when the model cannot be
/// used now. Changes this chat only, and never a turn already running.
#[tauri::command]
#[specta::specta]
pub async fn set_conversation_model_choice(
    conversation_id: String,
    choice: ChatModelChoice,
    container: State<'_, Container>,
) -> Result<ConversationDto, ApiError> {
    conversation_impl::set_conversation_model_choice_impl(
        conversation_id,
        choice,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_conversation(
    request: GetConversationRequestDto,
    container: State<'_, Container>,
) -> Result<GetConversationResponseDto, ApiError> {
    conversation_impl::get_conversation_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversations(
    query: ListConversationsQuery,
    container: State<'_, Container>,
) -> Result<ListConversationsResponseDto, ApiError> {
    conversation_impl::list_conversations_impl(query, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_conversation(
    request: DeleteConversationRequestDto,
    container: State<'_, Container>,
) -> Result<DeleteConversationResponseDto, ApiError> {
    conversation_impl::delete_conversation_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_conversation_messages(
    request: GetConversationMessagesRequestDto,
    container: State<'_, Container>,
) -> Result<GetConversationMessagesResponseDto, ApiError> {
    conversation_impl::get_conversation_messages_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn rename_conversation(
    request: RenameConversationRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::rename_conversation_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn chat_with_conversation(
    container: State<'_, Container>,
    conversation_id: Option<String>,
    message: String,
    tool_preferences: Option<ToolPreferences>,
    cancel_only: Option<bool>,
    request_id: Option<String>,
    attachment_names: Option<Vec<String>>,
    attachment_document_ids: Option<Vec<String>>,
    attachment_image_ids: Option<Vec<String>>,
    window: tauri::Window,
) -> Result<ChatResponse, ApiError> {
    conversation_impl::chat_with_conversation_impl(
        container.inner(),
        conversation_id,
        message,
        tool_preferences,
        cancel_only,
        request_id,
        attachment_names,
        attachment_document_ids,
        attachment_image_ids,
        window,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn create_conversation_space(
    request: CreateConversationSpaceRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationSpaceDto, ApiError> {
    conversation_impl::create_conversation_space(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversation_spaces(
    container: State<'_, Container>,
) -> Result<Vec<ConversationSpaceDto>, ApiError> {
    conversation_impl::list_conversation_spaces_impl(container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn create_journal(
    request: CreateConversationJournalRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationJournalDto, ApiError> {
    conversation_impl::create_journal_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_journals(
    container: State<'_, Container>,
) -> Result<Vec<ConversationJournalDto>, ApiError> {
    conversation_impl::list_journals_impl(container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn update_journal(
    request: UpdateConversationJournalRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationJournalDto, ApiError> {
    conversation_impl::update_journal_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn archive_journal(
    request: ArchiveConversationJournalRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::archive_journal_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_journal(
    request: DeleteConversationJournalRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::delete_journal_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversation_space_members(
    space_id: String,
    container: State<'_, Container>,
) -> Result<Vec<ConversationSpaceMemberDto>, ApiError> {
    conversation_impl::list_conversation_space_members_impl(space_id, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_conversation_space_member(
    request: UpsertConversationSpaceMemberRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationSpaceMemberDto, ApiError> {
    conversation_impl::upsert_conversation_space_member_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_conversation_space_member(
    request: RemoveConversationSpaceMemberRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::remove_conversation_space_member_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn update_conversation_space(
    request: UpdateConversationSpaceRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationSpaceDto, ApiError> {
    conversation_impl::update_conversation_space_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn archive_conversation_space(
    request: ArchiveConversationSpaceRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::archive_conversation_space_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn move_conversation_to_space(
    request: MoveConversationToSpaceRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::move_conversation_to_space_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn add_conversation_to_journal(
    request: AddConversationToJournalRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::add_conversation_to_journal_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_conversation_from_journal(
    request: RemoveConversationFromJournalRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::remove_conversation_from_journal_impl(request, container.inner()).await
}

/// The documents a chat in `space_id` is allowed to read, newest first.
///
/// What the composer's `@` picker offers. Answered from the space's retrieval
/// scope and nothing else, so it can never name a document the turn could not
/// then search.
#[tauri::command]
#[specta::specta]
pub async fn list_space_documents(
    space_id: Option<String>,
    conversation_id: Option<String>,
    query: Option<String>,
    limit: Option<u32>,
    container: State<'_, Container>,
) -> Result<Vec<SpaceDocumentDto>, ApiError> {
    conversation_impl::list_space_documents_impl(
        space_id,
        conversation_id,
        query,
        limit,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversation_linked_documents(
    conversation_id: String,
    container: State<'_, Container>,
) -> Result<Vec<ConversationLinkedDocumentDto>, ApiError> {
    conversation_impl::list_conversation_linked_documents_impl(conversation_id, container.inner())
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_conversation_linked_document(
    conversation_id: String,
    document_id: String,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::remove_conversation_linked_document_impl(
        conversation_id,
        document_id,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn add_conversation_web_source(
    conversation_id: String,
    url: String,
    title: Option<String>,
    excerpt: Option<String>,
    relevance_score: Option<f32>,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::add_conversation_web_source_impl(
        conversation_id,
        url,
        title,
        excerpt,
        relevance_score,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversation_web_sources(
    conversation_id: String,
    container: State<'_, Container>,
) -> Result<Vec<ConversationWebSourceDto>, ApiError> {
    conversation_impl::list_conversation_web_sources_impl(conversation_id, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_conversation_web_source(
    conversation_id: String,
    source_id: String,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::remove_conversation_web_source_impl(
        conversation_id,
        source_id,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_document_space_memberships(
    document_id: String,
    container: State<'_, Container>,
) -> Result<Vec<DocumentSpaceMembershipDto>, ApiError> {
    conversation_impl::list_document_space_memberships_impl(document_id, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_document_space_membership(
    document_id: String,
    space_id: String,
    assigned: bool,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_document_space_membership_impl(
        document_id,
        space_id,
        assigned,
        container.inner(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_documents_space_membership(
    document_ids: Vec<String>,
    space_id: String,
    assigned: bool,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_documents_space_membership_impl(
        document_ids,
        space_id,
        assigned,
        container.inner(),
    )
    .await
}

/// Move a chat's attachments into the library.
#[tauri::command]
#[specta::specta]
pub async fn add_documents_to_library(
    document_ids: Vec<String>,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::add_documents_to_library_impl(document_ids, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_conversation_saved(
    request: SetConversationStateRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_conversation_saved_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_conversation_bookmarked(
    request: SetConversationStateRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_conversation_bookmarked_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_conversation_pinned(
    request: SetConversationStateRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_conversation_pinned_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_conversation_archived(
    request: SetConversationStateRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::set_conversation_archived_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn bookmark_conversation_message(
    request: BookmarkConversationMessageRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::bookmark_conversation_message_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn unbookmark_conversation_message(
    request: UnbookmarkConversationMessageRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::unbookmark_conversation_message_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_conversation_message(
    request: DeleteConversationMessageRequestDto,
    container: State<'_, Container>,
) -> Result<RenameConversationResponseDto, ApiError> {
    conversation_impl::delete_conversation_message_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_message_bookmarks(
    query: ListMessageBookmarksQueryDto,
    container: State<'_, Container>,
) -> Result<ListMessageBookmarksResponseDto, ApiError> {
    conversation_impl::list_message_bookmarks_impl(query, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversations_explorer(
    query: ListConversationsExplorerQueryDto,
    container: State<'_, Container>,
) -> Result<ListConversationsResponseDto, ApiError> {
    conversation_impl::list_conversations_explorer_impl(query, container.inner()).await
}

/// Pins or unpins an entry in one journal.
#[tauri::command]
#[specta::specta]
pub async fn set_journal_entry_pinned(
    request: SetJournalEntryPinnedRequestDto,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    conversation_impl::set_journal_entry_pinned_impl(request, container.inner()).await
}

/// The conversations pinned in a journal, the most recently pinned first.
#[tauri::command]
#[specta::specta]
pub async fn list_journal_entry_pins(
    journal_space_id: String,
    container: State<'_, Container>,
) -> Result<Vec<String>, ApiError> {
    conversation_impl::list_journal_entry_pins_impl(journal_space_id, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_journal_conversations(
    query: ListJournalConversationsQueryDto,
    container: State<'_, Container>,
) -> Result<ListConversationsResponseDto, ApiError> {
    conversation_impl::list_journal_conversations_impl(query, container.inner()).await
}

/// Starts a journal synthesis as a job. Its progress arrives on
/// `jobs://status`; once it completes, its result is read with
/// `get_journal_synthesis_result` and saved by the renderer.
#[tauri::command]
#[specta::specta]
pub async fn synthesize_journal_entries(
    request: StartJournalSynthesisRequestDto,
    container: State<'_, Container>,
) -> Result<JournalSynthesisDto, ApiError> {
    Ok(conversation_impl::synthesize_journal_entries_impl(request, container.jobs()).await?)
}

/// Every synthesis not yet saved or dismissed: running, finished, or ended
/// without a result.
#[tauri::command]
#[specta::specta]
pub async fn list_journal_syntheses(
    container: State<'_, Container>,
) -> Result<Vec<JournalSynthesisDto>, ApiError> {
    Ok(conversation_impl::list_journal_syntheses_impl(container.jobs()).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_journal_synthesis_result(
    job_id: String,
    container: State<'_, Container>,
) -> Result<SynthesizeJournalEntriesResponseDto, ApiError> {
    Ok(conversation_impl::get_journal_synthesis_result_impl(&job_id, container.jobs()).await?)
}

/// Records that a finished synthesis was saved to its destination. False when
/// it already had been.
#[tauri::command]
#[specta::specta]
pub async fn mark_journal_synthesis_applied(
    job_id: String,
    container: State<'_, Container>,
) -> Result<bool, ApiError> {
    Ok(conversation_impl::mark_journal_synthesis_applied_impl(&job_id, container.jobs()).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_journal_synthesis(
    job_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    Ok(conversation_impl::dismiss_journal_synthesis_impl(&job_id, container.jobs()).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn retry_journal_synthesis(
    job_id: String,
    container: State<'_, Container>,
) -> Result<JournalSynthesisDto, ApiError> {
    Ok(conversation_impl::retry_journal_synthesis_impl(&job_id, container.jobs()).await?)
}

/// Delete every message after `message_id` (and it too when `inclusive`),
/// returning what remains.
#[tauri::command]
#[specta::specta]
pub async fn truncate_conversation_after(
    request: TruncateConversationAfterRequestDto,
    container: State<'_, Container>,
) -> Result<TruncateConversationAfterResponseDto, ApiError> {
    conversation_impl::truncate_conversation_after_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn create_conversation_tangent(
    request: CreateTangentRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationTangentDto, ApiError> {
    conversation_impl::create_conversation_tangent_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_conversation_tangents(
    request: GetConversationRequestDto,
    container: State<'_, Container>,
) -> Result<Vec<ConversationTangentDto>, ApiError> {
    conversation_impl::list_conversation_tangents_impl(request.conversation_id, container.inner())
        .await
}

/// Opens a tangent on a range of code, from the thread it was asked in.
#[tauri::command]
#[specta::specta]
pub async fn create_code_tangent(
    request: CreateCodeTangentRequestDto,
    container: State<'_, Container>,
) -> Result<ConversationTangentDto, ApiError> {
    conversation_impl::create_conversation_code_tangent_impl(request, container.inner()).await
}

/// The tangents on one file of a repository, for the marks in its gutter.
#[tauri::command]
#[specta::specta]
pub async fn list_code_tangents(
    request: ListCodeTangentsRequestDto,
    container: State<'_, Container>,
) -> Result<Vec<ConversationTangentDto>, ApiError> {
    conversation_impl::list_code_tangents_impl(request, container.inner()).await
}

/// How many tangents each file of a repository has, for the counts in its file lists.
#[tauri::command]
#[specta::specta]
pub async fn list_code_tangent_summaries(
    request: ListCodeTangentSummariesRequestDto,
    container: State<'_, Container>,
) -> Result<Vec<CodeTangentSummaryDto>, ApiError> {
    conversation_impl::list_code_tangent_summaries_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn promote_conversation_tangent(
    request: GetConversationRequestDto,
    container: State<'_, Container>,
) -> Result<crate::features::conversation::dto::ConversationDto, ApiError> {
    conversation_impl::promote_conversation_tangent_impl(request.conversation_id, container.inner())
        .await
}

/// Create a sibling conversation carrying the messages up to a chosen turn.
#[tauri::command]
#[specta::specta]
pub async fn fork_conversation(
    request: ForkConversationRequestDto,
    container: State<'_, Container>,
) -> Result<ForkConversationResponseDto, ApiError> {
    conversation_impl::fork_conversation_impl(request, container.inner()).await
}

/// Summarize a conversation and open a new one in the same space that starts
/// from the summary. Takes minutes on a local model: it is one or more full
/// generations.
#[tauri::command]
#[specta::specta]
pub async fn continue_in_new_conversation(
    request: ContinueInNewConversationRequestDto,
    container: State<'_, Container>,
) -> Result<ContinueInNewConversationResponseDto, ApiError> {
    conversation_impl::continue_in_new_conversation_impl(request, container.inner()).await
}

/// Re-run the last user message, streaming over `llm-stream` exactly like a
/// normal send. The user message is not duplicated.
///
/// `model` answers this regeneration only ("Try with another model"):
/// nothing is persisted, and the chat's own choice is unchanged.
///
/// Flat args, mirroring `chat_with_conversation`, because this re-enters the
/// same streaming flow and needs the same `window`.
#[tauri::command]
#[specta::specta]
pub async fn regenerate_response(
    container: State<'_, Container>,
    conversation_id: String,
    tool_preferences: Option<ToolPreferences>,
    request_id: Option<String>,
    model: Option<ModelRef>,
    window: tauri::Window,
) -> Result<ChatResponse, ApiError> {
    conversation_impl::regenerate_response_impl(
        container.inner(),
        conversation_id,
        tool_preferences,
        request_id,
        model,
        window,
    )
    .await
}

/// Compact a conversation's oldest messages into an LLM summary.
///
/// The oldest messages (everything except the most recent
/// `keepRecentMessages`, default 4) are summarized by the LLM and folded into
/// a single context note. The original messages stay in the history for
/// display; only the LLM context switches to the summary.
#[tauri::command]
#[specta::specta]
pub async fn manage_knowledge(
    request: crate::features::conversation::knowledge_dto::KnowledgeRequestDto,
    container: State<'_, Container>,
) -> Result<crate::features::conversation::knowledge_dto::KnowledgeResponseDto, ApiError> {
    conversation_impl::manage_knowledge_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_conversation_memory(
    request: crate::features::conversation::memory_dto::GetConversationMemoryRequestDto,
    container: State<'_, Container>,
) -> Result<crate::features::conversation::memory_dto::ConversationMemoryDetailsDto, ApiError> {
    conversation_impl::get_conversation_memory_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn compact_conversation(
    request: CompactConversationRequestDto,
    container: State<'_, Container>,
) -> Result<CompactConversationResponseDto, ApiError> {
    conversation_impl::compact_conversation_impl(request, container.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_conversation_compaction(
    conversation_id: String,
    container: State<'_, Container>,
) -> Result<bool, ApiError> {
    conversation_impl::cancel_conversation_compaction_impl(conversation_id, container.inner()).await
}

/// Corpus-derived opening questions for the Chat empty state, drawn from the
/// documents one space can see. A blank `space_id` means General.
#[tauri::command]
#[specta::specta]
pub async fn generate_chat_starters(
    container: State<'_, Container>,
    space_id: Option<String>,
) -> Result<ChatStartersDto, ApiError> {
    crate::features::conversation::starters::generate_chat_starters_impl(
        container.inner(),
        space_id,
    )
    .await
}
