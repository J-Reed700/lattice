
import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type {
  ApiResult,
  Conversation,
  ToolPreferences,
  GetConversationMessagesResponse,
  CreateConversationResponse,
  ListConversationsResponse,
  GetConversationResponse,
  RenameConversationResponse,
  DeleteConversationResponse,
  ConversationSpaceDto,
  ConversationJournalDto,
  ConversationSpaceMemberDto,
  CreateConversationSpaceRequest,
  CreateConversationJournalRequest,
  UpdateConversationSpaceRequest,
  UpdateConversationJournalRequest,
  ArchiveConversationSpaceRequest,
  ArchiveConversationJournalRequest,
  DeleteConversationJournalRequest,
  MoveConversationToSpaceRequest,
  AddConversationToJournalRequest,
  RemoveConversationFromJournalRequest,
  UpsertConversationSpaceMemberRequest,
  RemoveConversationSpaceMemberRequest,
  SetConversationStateRequest,
  ListConversationsExplorerQuery,
  ListJournalConversationsQuery,
  DeleteConversationMessageRequest,
  BookmarkConversationMessageRequest,
  UnbookmarkConversationMessageRequest,
  ListMessageBookmarksQuery,
  ListMessageBookmarksResponse,
  ConversationLinkedDocumentDto,
  ConversationWebSourceDto,
  DocumentSpaceMembershipDto,
  SpaceDocument,
} from '@/types';

export const chatApi = {
  createConversationTangent: (request: Wire.CreateTangentRequestDto): Promise<ApiResult<Wire.ConversationTangentDto>> =>
    apiCall('create_conversation_tangent', { request }),

  listConversationTangents: (conversationId: string): Promise<ApiResult<Wire.ConversationTangentDto[]>> =>
    apiCall('list_conversation_tangents', { request: { conversationId } }),

  /** Opens a tangent on a range of code, from the thread it is asked in. */
  createCodeTangent: (request: Wire.CreateCodeTangentRequestDto): Promise<ApiResult<Wire.ConversationTangentDto>> =>
    apiCall('create_code_tangent', { request }),

  /** The tangents on one file of a repository, in file order. */
  listCodeTangents: (root: string, path: string): Promise<ApiResult<Wire.ConversationTangentDto[]>> =>
    apiCall('list_code_tangents', { request: { root, path } }),

  /**
   * How many tangents each file of a repository has, one row per file and
   * version of it (a commit, or `null` for the files on disk), so a list of
   * files can show its counts without reading every file's tangents.
   */
  listCodeTangentSummaries: (root: string): Promise<ApiResult<Wire.CodeTangentSummaryDto[]>> =>
    apiCall('list_code_tangent_summaries', { request: { root } }),

  promoteConversationTangent: (conversationId: string): Promise<ApiResult<Wire.ConversationDto>> =>
    apiCall('promote_conversation_tangent', { request: { conversationId } }),

  /**
   * Creates a new conversation for multi-turn Q&A with context.
   * Initializes a conversation thread that maintains context across multiple
   * question-answering interactions.
   *
   * A new chat answers with the Settings default until it chooses a model
   * of its own, so creating one needs no model and never fails for want of
   * one: the first turn reports what is missing.
   *
   * @param title - Human-readable conversation title
   * @param systemPrompt - Optional system instructions to guide LLM behavior
   * @returns Response with created conversation and status
   */
  createConversation: async (
    title: string,
    systemPrompt?: string,
  ): Promise<ApiResult<CreateConversationResponse>> =>
    apiCall('create_conversation', {
      request: {
        title,
        systemPrompt: systemPrompt ?? null,
      },
    }),

  /**
   * Sets the model this one conversation answers with: a model of its own,
   * or the Settings default. Validates that the model can be used now and
   * returns the saved conversation; never loads a model, and never touches
   * Settings or any other conversation.
   */
  setConversationModelChoice: async (
    conversationId: string,
    choice: Wire.ChatModelChoice,
  ): Promise<ApiResult<Wire.ConversationDto>> =>
    apiCall('set_conversation_model_choice', {
      conversationId,
      choice,
    }),

  /**
   * Lists conversations, most recently updated first.
   *
   * @param limit - At most this many conversations; omitted, every conversation
   * @param offset - Number of conversations to skip (default: 0)
   * @returns Response with the page of conversations
   */
  listConversations: async (
    limit?: number,
    offset?: number,
  ): Promise<ApiResult<ListConversationsResponse>> =>
    apiCall('list_conversations', {
      query: {
        limit: limit ?? null,
        offset: offset ?? null,
      },
    }),

  /**
   * Retrieves a single conversation by ID.
   * Returns conversation metadata without loading message history.
   *
   * @param conversationId - Unique identifier of the conversation to retrieve
   * @returns Response with conversation metadata or null if not found
   */
  getConversation: async (
    conversationId: string,
  ): Promise<ApiResult<GetConversationResponse>> =>
    apiCall('get_conversation', {
      request: {
        conversationId,
      },
    }),

  /**
   * Retrieves all messages for a conversation.
   * Returns complete message history in chronological order.
   *
   * @param conversationId - Unique identifier of the conversation
   * @returns Response with messages and total count
   */
  getConversationMessages: async (
    conversationId: string,
  ): Promise<ApiResult<GetConversationMessagesResponse>> =>
    apiCall(
      'get_conversation_messages',
      {
        request: {
          conversationId,
        },
      },
    ),

  /**
   * Renames a conversation with a new title.
   * Updates the conversation's title (sanitized for security).
   *
   * @param conversationId - Unique identifier of the conversation to rename
   * @param newTitle - New title for the conversation
   * @returns Response with status message
   */
  renameConversation: async (
    conversationId: string,
    newTitle: string,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('rename_conversation', {
      request: {
        conversationId,
        newTitle,
      },
    }),

  /**
   * Sends a message to a conversation and receives an AI response.
   * Creates a new conversation if conversationId is null.
   *
   * @param conversationId - ID of existing conversation, or null to create new one
   * @param message - User's message text
   * @param attachmentNames - File names to stamp on the message, for the chips in history
   * @param attachmentDocumentIds - Documents this message brought in; the turn reads them whole
   * @param attachmentImageIds - Pictures attached to the draft (`attachMessageImages`); the message claims them
   * @returns Response containing conversation ID, all messages, and context usage
   */
  chatWithConversation: async (
    conversationId: string | null,
    message: string,
    toolPreferences?: ToolPreferences,
    requestId?: string,
    attachmentNames?: string[],
    attachmentDocumentIds?: string[],
    attachmentImageIds?: string[],
  ): Promise<ApiResult<Wire.ChatResponse>> =>
    apiCall('chat_with_conversation', {
      conversationId,
      message,
      requestId,
      toolPreferences,
      attachmentNames,
      attachmentDocumentIds,
      attachmentImageIds,
    }),

  /**
   * Stores pictures the reader attached to a draft. They belong to the
   * conversation but to no message until a send names their ids.
   */
  attachMessageImages: (conversationId: string, paths: string[]): Promise<ApiResult<Wire.ChatImageDto[]>> =>
    apiCall('attach_message_images', { conversationId, paths }),

  /** Lets go of draft pictures that were removed or discarded before a send. */
  releaseMessageImages: (conversationId: string, imageIds: string[]): Promise<ApiResult<null>> =>
    apiCall('release_message_images', { conversationId, imageIds }),

  /** A copy of a sent picture, staged on the draft so the next turn shows it again. */
  restageMessageImage: (conversationId: string, imageId: string): Promise<ApiResult<Wire.ChatImageDto>> =>
    apiCall('restage_message_image', { conversationId, imageId }),

  /**
   * Cancels active model generation for a conversation if one is currently in-flight.
   */
  cancelConversationGeneration: async (
    conversationId: string,
    requestId: string,
  ): Promise<ApiResult<null>> => {
    const response = await apiCall(
      'chat_with_conversation',
      {
        conversationId,
        message: '',
        requestId,
        cancelOnly: true,
      },
    );
    if (!response.ok) {
      return response;
    }
    return { ok: true, data: null };
  },

  /**
   * Deletes a conversation and all associated messages.
   * This operation is irreversible.
   *
   * @param conversationId - Unique identifier of the conversation to delete
   * @returns Response with status message
   */
  deleteConversation: async (
    conversationId: string,
  ): Promise<ApiResult<DeleteConversationResponse>> =>
    apiCall('delete_conversation', {
      request: {
        conversationId,
      },
    }),

  /**
   * Creates a conversation space (environment) with optional defaults.
   */
  createConversationSpace: async (
    request: CreateConversationSpaceRequest,
  ): Promise<ApiResult<ConversationSpaceDto>> =>
    apiCall('create_conversation_space', {
      request,
    }),

  /**
   * Lists all conversation spaces.
   */
  listConversationSpaces: async (): Promise<
    ApiResult<ConversationSpaceDto[]>
  > => apiCall('list_conversation_spaces'),

  /**
   * Creates a journal notebook.
   */
  createJournal: async (
    request: CreateConversationJournalRequest,
  ): Promise<ApiResult<ConversationJournalDto>> =>
    apiCall('create_journal', { request }),

  /**
   * Lists all journals.
   */
  listJournals: async (): Promise<ApiResult<ConversationJournalDto[]>> =>
    apiCall('list_journals'),

  /**
   * Lists members for a specific conversation space.
   */
  listConversationSpaceMembers: async (
    spaceId: string,
  ): Promise<ApiResult<ConversationSpaceMemberDto[]>> =>
    apiCall(
      'list_conversation_space_members',
      {
        spaceId,
      },
    ),

  /**
   * Adds/updates a conversation space member and role.
   */
  upsertConversationSpaceMember: async (
    request: UpsertConversationSpaceMemberRequest,
  ): Promise<ApiResult<ConversationSpaceMemberDto>> =>
    apiCall(
      'upsert_conversation_space_member',
      { request },
    ),

  /**
   * Removes a member from a conversation space.
   */
  removeConversationSpaceMember: async (
    request: RemoveConversationSpaceMemberRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'remove_conversation_space_member',
      { request },
    ),

  /**
   * Updates a conversation space.
   */
  updateConversationSpace: async (
    request: UpdateConversationSpaceRequest,
  ): Promise<ApiResult<ConversationSpaceDto>> =>
    apiCall('update_conversation_space', {
      request,
    }),

  /**
   * Archives/unarchives a conversation space.
   */
  archiveConversationSpace: async (
    request: ArchiveConversationSpaceRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('archive_conversation_space', {
      request,
    }),

  // The `*ConversationThread` wrappers that used to live here were removed:
  // the feature was renamed thread → space on the backend, so they invoked
  // `create_conversation_thread` and friends, none of which are registered
  // Tauri commands. Use the `*ConversationSpace` functions above.

  /**
   * Updates a journal notebook.
   */
  updateJournal: async (
    request: UpdateConversationJournalRequest,
  ): Promise<ApiResult<ConversationJournalDto>> =>
    apiCall('update_journal', { request }),

  /**
   * Archives/unarchives a journal notebook.
   */
  archiveJournal: async (
    request: ArchiveConversationJournalRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('archive_journal', { request }),

  /**
   * Permanently deletes a journal notebook.
   */
  deleteJournal: async (
    request: DeleteConversationJournalRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('delete_journal', { request }),

  /**
   * Moves a conversation to a space.
   */
  moveConversationToSpace: async (
    request: MoveConversationToSpaceRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('move_conversation_to_space', {
      request,
    }),

  /**
   * Adds a conversation to a journal without changing its owning space.
   */
  addConversationToJournal: async (
    request: AddConversationToJournalRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('add_conversation_to_journal', {
      request,
    }),

  /**
   * Removes a conversation from a journal entry deck.
   */
  removeConversationFromJournal: async (
    request: RemoveConversationFromJournalRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'remove_conversation_from_journal',
      { request },
    ),

  /**
   * Sets the "saved" state for a conversation.
   */
  setConversationSaved: async (
    request: SetConversationStateRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('set_conversation_saved', {
      request,
    }),

  /**
   * Sets the "bookmarked" state for a conversation.
   */
  setConversationBookmarked: async (
    request: SetConversationStateRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('set_conversation_bookmarked', {
      request,
    }),

  /**
   * Sets the "pinned" state for a conversation.
   */
  setConversationPinned: async (
    request: SetConversationStateRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('set_conversation_pinned', {
      request,
    }),

  /**
   * Sets the "archived" state for a conversation.
   */
  setConversationArchived: async (
    request: SetConversationStateRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('set_conversation_archived', {
      request,
    }),

  /**
   * Deletes a specific message from a conversation.
   */
  deleteConversationMessage: async (
    request: DeleteConversationMessageRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('delete_conversation_message', {
      request,
    }),

  /**
   * Bookmarks a specific message in a conversation (upsert by message).
   */
  bookmarkConversationMessage: async (
    request: BookmarkConversationMessageRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'bookmark_conversation_message',
      { request },
    ),

  /**
   * Removes a message bookmark from a conversation.
   */
  unbookmarkConversationMessage: async (
    request: UnbookmarkConversationMessageRequest,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'unbookmark_conversation_message',
      { request },
    ),

  /**
   * Lists message-level bookmarks with optional conversation and text filters.
   */
  listMessageBookmarks: async (
    query: ListMessageBookmarksQuery,
  ): Promise<ApiResult<ListMessageBookmarksResponse>> =>
    apiCall('list_message_bookmarks', { query }),

  /**
   * Lists conversations for the explorer with filters and text search.
   */
  listConversationsExplorer: async (
    query: ListConversationsExplorerQuery,
  ): Promise<ApiResult<ListConversationsResponse>> =>
    apiCall('list_conversations_explorer', { query }),

  /**
   * Lists conversations included in a journal (additive membership).
   */
  listJournalConversations: async (
    query: ListJournalConversationsQuery,
  ): Promise<ApiResult<ListConversationsResponse>> =>
    apiCall('list_journal_conversations', {
      query,
    }),

  /** The conversations pinned in a journal, the most recently pinned first. */
  listJournalEntryPins: (
    journalSpaceId: string,
  ): Promise<ApiResult<string[]>> =>
    apiCall('list_journal_entry_pins', { journalSpaceId }),

  /** Pins or unpins an entry in one journal; the Chat sidebar's pin is separate. */
  setJournalEntryPinned: (
    request: Wire.SetJournalEntryPinnedRequestDto,
  ): Promise<ApiResult<null>> =>
    apiCall('set_journal_entry_pinned', { request }),

  /**
   * The documents a chat in this space may read, newest first.
   *
   * `spaceId` of `null` means General. The backend answers from the same
   * allow-list retrieval uses, so what this offers is exactly what a turn can
   * search — never a superset. `limit` is clamped to 50 there.
   */
  listSpaceDocuments: async (
    spaceId: string | null,
    conversationId: string | null,
    query: string,
    limit: number,
  ): Promise<ApiResult<SpaceDocument[]>> =>
    apiCall('list_space_documents', {
      spaceId,
      conversationId,
      query,
      limit,
    }),

  /**
   * Lists documents currently linked to a conversation context.
   */
  listConversationLinkedDocuments: async (
    conversationId: string,
  ): Promise<ApiResult<ConversationLinkedDocumentDto[]>> =>
    apiCall(
      'list_conversation_linked_documents',
      {
        conversationId,
      },
    ),

  /**
   * Removes a linked document reference from a conversation.
   */
  removeConversationLinkedDocument: async (
    conversationId: string,
    documentId: string,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'remove_conversation_linked_document',
      {
        conversationId,

        documentId,
      },
    ),

  /**
   * Adds or updates a non-ingested web source linked to a conversation.
   */
  addConversationWebSource: async (
    conversationId: string,
    url: string,
    options?: {
      title?: string;
      excerpt?: string;
      relevanceScore?: number;
    },
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('add_conversation_web_source', {
      conversationId,
      url,
      title: options?.title,
      excerpt: options?.excerpt,

      relevanceScore: options?.relevanceScore,
    }),

  /**
   * Lists non-ingested web sources currently linked to a conversation context.
   */
  listConversationWebSources: async (
    conversationId: string,
  ): Promise<ApiResult<ConversationWebSourceDto[]>> =>
    apiCall('list_conversation_web_sources', {
      conversationId,
    }),

  /**
   * Removes a linked web source from a conversation context.
   */
  removeConversationWebSource: async (
    conversationId: string,
    sourceId: string,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'remove_conversation_web_source',
      {
        conversationId,

        sourceId,
      },
    ),

  /**
   * Lists all spaces currently assigned to a document.
   */
  listDocumentSpaceMemberships: async (
    documentId: string,
  ): Promise<ApiResult<DocumentSpaceMembershipDto[]>> =>
    apiCall(
      'list_document_space_memberships',
      {
        documentId,
      },
    ),

  /**
   * Assigns or removes a document from a space scope.
   */
  setDocumentSpaceMembership: async (
    documentId: string,
    spaceId: string,
    assigned: boolean,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'set_document_space_membership',
      {
        documentId,

        spaceId,
        assigned,
      },
    ),

  /**
   * Deletes every message after `messageId` (and `messageId` itself when
   * `inclusive`). Returns the remaining messages so callers can replace their
   * cache rather than reason about what was removed.
   */
  truncateConversationAfter: async (
    conversationId: string,
    messageId: string,
    inclusive = false,
  ): Promise<
    ApiResult<{
      conversationId: string;
      deletedCount: number;
      messages: Wire.MessageDto[];
    }>
  > =>
    apiCall('truncate_conversation_after', {
      request: { conversationId, messageId, inclusive },
    }),

  /** Creates a sibling conversation copying messages up to `upToMessageId`. */
  forkConversation: async (
    conversationId: string,
    upToMessageId?: string,
  ): Promise<
    ApiResult<{ conversation: Conversation; copiedMessageCount: number }>
  > =>
    apiCall('fork_conversation', {
      request: { conversationId, upToMessageId },
    }),

  /**
   * Summarizes a conversation and opens a new one in the same space whose
   * first message is that summary. One or more full generations: minutes on
   * a local model.
   */
  continueInNewConversation: async (
    conversationId: string,
  ): Promise<ApiResult<{ conversation: Conversation }>> =>
    apiCall('continue_in_new_conversation', {
      request: { conversationId },
    }),

  /**
   * Re-runs the last user message. Streams over `llm-stream` exactly like
   * `chatWithConversation`; the user message is not duplicated. `model`
   * answers this one regeneration with that model and persists nothing: the
   * chat's own choice and Settings stay as they are.
   */
  regenerateResponse: async (
    conversationId: string,
    toolPreferences?: ToolPreferences,
    requestId?: string,
    model?: Wire.ModelRef,
  ): Promise<ApiResult<Wire.ChatResponse>> =>
    apiCall('regenerate_response', {
      conversationId,
      toolPreferences,
      requestId,
      model: model ?? null,
    }),

  /**
   * Folds the conversation's oldest messages into an LLM summary. The raw
   * messages stay in the history; only the LLM context switches to the
   * summary. Returns the applied compaction record.
   */
  compactConversation: async (
    conversationId: string,
    keepRecentMessages?: number,
  ): Promise<ApiResult<{ compaction: Wire.CompactionRecordDto; memory?: Wire.CompactionMemoryDto }>> =>
    apiCall('compact_conversation', {
      request: {
        conversationId,
        keepRecentMessages: keepRecentMessages ?? null,
      },
    }),

  /**
   * Cancels an in-flight manual `/compact` run for a conversation. Returns
   * `true` when an active run was signalled to stop.
   */
  cancelConversationCompaction: async (
    conversationId: string,
  ): Promise<ApiResult<boolean>> =>
    apiCall('cancel_conversation_compaction', { conversationId }),

  /**
   * Reads what the bounded memory layer currently holds for one conversation:
   * the active items with the quotations behind them, the counts, and the
   * `mode` that says whether any of it is usable.
   *
   * This read view resolves original quotations. manageKnowledge preserves
   * new user-authored source messages for additions and corrections.
   *
   * `includeHistory` also returns superseded and resolved items, for "what was
   * my original budget?".
   */
  manageKnowledge: async (
    request: Wire.KnowledgeRequestDto,
  ): Promise<ApiResult<Wire.KnowledgeResponseDto>> =>
    apiCall('manage_knowledge', { request }),

  getConversationMemory: async (
    conversationId: string,
    includeHistory?: boolean,
  ): Promise<ApiResult<Wire.ConversationMemoryDetailsDto>> =>
    apiCall('get_conversation_memory', {
      request: { conversationId, includeHistory: includeHistory ?? null },
    }),

  /**
   * Assigns or removes multiple documents from a space scope.
   */
  setDocumentsSpaceMembership: async (
    documentIds: string[],
    spaceId: string,
    assigned: boolean,
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall(
      'set_documents_space_membership',
      {
        documentIds,

        spaceId,
        assigned,
      },
    ),

  /**
   * Files a chat's attachments in the library.
   *
   * An attached file belongs to the conversation it arrived in: it is not
   * listed in the library, no other chat can search it, and it is deleted with
   * the conversation. This is the one way out of that — afterwards it is an
   * ordinary document. Documents that were never attachments are untouched.
   */
  addDocumentsToLibrary: async (
    documentIds: string[],
  ): Promise<ApiResult<RenameConversationResponse>> =>
    apiCall('add_documents_to_library', {
      documentIds,
    }),
};
