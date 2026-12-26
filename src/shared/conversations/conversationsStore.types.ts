import type { ChatModelChoice, ModelRef } from '@/lib/bindings';
import type {
  ConversationLinkedDocumentDto,
  ConversationSpaceDto,
  ConversationWebSourceDto,
  DocumentSpaceMembershipDto,
} from '@/types';
import type {
  ChatImage,
  CompactionRecord,
  Conversation,
  ConversationMessageBookmark,
  MessageVerificationSummary,
  OptimisticMessage,
  RetrievalTrace,
  SourceWithMetadata,
  ToolPreferences,
  TurnModel,
  TurnRecord,
  TurnStep,
} from '@/types/conversation';

/**
 * How one generation turn ended.
 *
 * `busy` and `cancelled` are neither success nor failure: nothing was answered,
 * but nothing went wrong and the question was never taken away from the reader.
 * Callers must not announce an answer, or an error, for either.
 */
export type GenerationOutcome = 'answered' | 'busy' | 'cancelled' | 'failed';

/** How to re-run a turn. */
export interface RegenerateOptions {
  toolPreferences?: ToolPreferences;
  /** Answer this one time with this model; the chat's own choice is untouched. */
  model?: ModelRef;
}

/** How a `/compact` ended: the record it applied, user cancellation, or why it did not run. */
export type CompactionResult =
  | { ok: true; record: CompactionRecord; moreSourceRemains?: boolean }
  | { ok: false; cancelled: true }
  | { ok: false; cancelled?: false; error: string };

export type ConversationFilterMode =
  | 'all'
  | 'saved'
  | 'bookmarked'
  | 'pinned'
  | 'archived'
  | 'snippets';

export interface CreateConversationOptions {
  /** Whether to make the new conversation active in `/chat` (default `true`). */
  activate?: boolean;
  /** Whether to move `/chat`'s unsent staged files into the new conversation (default `true`). */
  migrateStaged?: boolean;
}

export interface LoadConversationsOverrides {
  spaceId?: string | null;
  filterMode?: ConversationFilterMode;
  searchQuery?: string;
}

export interface LoadMessageBookmarksOverrides {
  conversationId?: string;
  query?: string;
}

export interface ConversationsState {
  spaces: ConversationSpaceDto[];
  selectedSpaceId: string | null;
  filterMode: ConversationFilterMode;
  searchQuery: string;
  conversations: Conversation[];
  messageBookmarks: ConversationMessageBookmark[];
  messageBookmarkMap: Map<string, ConversationMessageBookmark>;
  activeConversationId: string | null;
  isLoading: boolean;
  /** The list could not be read and nothing is cached: an empty `conversations` then means unknown, not none. */
  conversationsUnavailable: boolean;
  isLoadingBookmarks: boolean;
  inFlightGenerations: Map<string, string>;
  error: string | null;
  optimisticMessages: Map<string, OptimisticMessage>;
  lastMessageSources: Map<string, SourceWithMetadata[]>;
  messageVerification: Map<string, MessageVerificationSummary>;
  /** Persisted retrieval trace keyed by assistant message id. */
  messageRetrieval: Map<string, RetrievalTrace>;
  /**
   * The persisted turn record keyed by assistant message id.
   *
   * Absent for every answer written before the record existed. Absent means
   * "not recorded", never a turn that did nothing.
   */
  messageTurn: Map<string, TurnRecord>;
  /** Live retrieval trace per conversation id, while a turn is in flight. */
  liveRetrieval: Map<string, RetrievalTrace>;
  /** What the in-flight turn has done so far, per conversation id. */
  liveSteps: Map<string, TurnStep[]>;
  /** The model the in-flight turn is pinned to, per conversation id. */
  liveModel: Map<string, TurnModel>;
  /** Text the composer should adopt on its next render. */
  composerDraft: string | null;
  linkedDocumentsByConversationId: Map<string, ConversationLinkedDocumentDto[]>;
  webSourcesByConversationId: Map<string, ConversationWebSourceDto[]>;
  documentSpaceMembershipsByDocumentId: Map<string, DocumentSpaceMembershipDto[]>;

  loadSpaces: () => Promise<void>;
  setSelectedSpace: (_spaceId: string | null) => void;
  setFilterMode: (_mode: ConversationFilterMode) => void;
  setSearchQuery: (_query: string) => void;
  loadConversations: (_overrides?: LoadConversationsOverrides) => Promise<void>;
  loadMessageBookmarks: (_overrides?: LoadMessageBookmarksOverrides) => Promise<void>;
  /**
   * `_spaceId` files the chat into that space instead of the one selected in
   * the sidebar — for a chat made on behalf of another chat, whose space is
   * the only right answer.
   */
  createConversation: (
    _title: string,
    _spaceId?: string | null,
    _options?: CreateConversationOptions
  ) => Promise<string>;
  /**
   * Set the model this chat answers with: its own, or the Settings default.
   * Changes this chat only; resolves with the saved conversation and throws
   * the backend's reason when the model cannot be used.
   */
  setConversationModelChoice: (_id: string, _choice: ChatModelChoice) => Promise<Conversation>;
  setConversationSaved: (_id: string, _value: boolean) => Promise<void>;
  setConversationBookmarked: (_id: string, _value: boolean) => Promise<void>;
  setConversationPinned: (_id: string, _value: boolean) => Promise<void>;
  setConversationArchived: (_id: string, _value: boolean) => Promise<void>;
  renameConversation: (_id: string, _title: string) => Promise<boolean>;
  bookmarkMessage: (
    _conversationId: string,
    _messageId: string,
    _title?: string | null,
    _note?: string | null
  ) => Promise<boolean>;
  unbookmarkMessage: (_conversationId: string, _messageId: string) => Promise<boolean>;
  moveConversationToSpace: (_id: string, _spaceId: string) => Promise<void>;
  loadConversationLinkedDocuments: (_conversationId: string) => Promise<void>;
  loadConversationWebSources: (_conversationId: string) => Promise<void>;
  addConversationWebSource: (
    _conversationId: string,
    _url: string,
    _options?: { title?: string; excerpt?: string; relevanceScore?: number }
  ) => Promise<boolean>;
  removeConversationWebSource: (_conversationId: string, _sourceId: string) => Promise<boolean>;
  removeConversationLinkedDocument: (_conversationId: string, _documentId: string) => Promise<void>;
  loadDocumentSpaceMemberships: (_documentId: string) => Promise<void>;
  setDocumentSpaceMembership: (
    _documentId: string,
    _spaceId: string,
    _assigned: boolean
  ) => Promise<void>;
  selectConversation: (_id: string) => Promise<void>;
  sendMessage: (
    _content: string,
    _conversationId?: string | null,
    _toolPreferences?: ToolPreferences,
    _attachmentNames?: string[],
    _attachmentDocumentIds?: string[],
    _attachmentImages?: ChatImage[]
  ) => Promise<GenerationOutcome | undefined>;
  retryFailedMessage: (_tempId: string) => Promise<void>;
  /**
   * Re-run the last user message. Resolves with how the turn ended; only
   * `'answered'` means an answer arrived, and only `'failed'` puts the question
   * back in the composer.
   */
  regenerateResponse: (
    _conversationId: string,
    _options?: RegenerateOptions
  ) => Promise<GenerationOutcome>;
  truncateAfter: (
    _conversationId: string,
    _messageId: string,
    _inclusive?: boolean
  ) => Promise<boolean>;
  forkConversation: (
    _conversationId: string,
    _upToMessageId?: string
  ) => Promise<string | null>;
  /**
   * Summarize a conversation into a new one in the same space and open it.
   * Resolves with the new id; throws on failure so the caller can say so.
   */
  continueInNewConversation: (_conversationId: string) => Promise<string>;
  /**
   * Fold the conversation's oldest messages into an LLM summary so the context
   * window carries the distilled past. Resolves with the applied compaction
   * record, or with why it could not run: the chat says either one in place.
   */
  compactConversation: (
    _conversationId: string,
    _keepRecentMessages?: number
  ) => Promise<CompactionResult>;
  cancelCompaction: (_conversationId: string) => Promise<void>;
  setComposerDraft: (_draft: string | null) => void;
  cancelGeneration: (_conversationId?: string | null) => Promise<void>;
  deleteMessage: (_conversationId: string, _messageId: string) => Promise<void>;
  deleteConversation: (_id: string) => Promise<boolean>;
  dismissFailedMessage: (_tempId: string) => void;
  clearError: () => void;
}
