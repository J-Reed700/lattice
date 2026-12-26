import { useCallback, useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useShallow } from 'zustand/react/shallow';

import { useApi } from '@/contexts/ApiContext';
import { fetchBookmarks, fetchConversationDetail, fetchMessages } from '@/features/chat/api/conversationQueryData';
import { clearScopedError, registerScopedConversation } from '@/features/chat/controller/conversationActionHelpers';
import { deriveMessageMetadata } from '@/features/chat/controller/messageMetadata';
import { reconcilePersistedMessages } from '@/features/chat/controller/optimisticMessages';
import { useTurnEnds } from '@/features/chat/hooks/useTurnEnds';
import { conversationUiStore, useConversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useStopSpeechOnChange } from '@/features/speech/hooks/useSpeech';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { ConversationSnapshotProvider, useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationsState, RegenerateOptions } from '@/shared/conversations/conversationsStore.types';
import { conversationDraftKey, setDraft } from '@/shared/drafts/drafts';
import type { Conversation, ConversationMessage, ConversationMessageBookmark } from '@/types/conversation';

const EMPTY_MESSAGES: ConversationMessage[] = [];
const NO_BOOKMARKS: ConversationMessageBookmark[] = [];

const wholeState = (state: ConversationsState) => state;

/**
 * Projects a single conversation into a nested `<ChatPanel />` subtree without
 * mutating the global `/chat` `activeConversationId`. Everything the
 * `ConversationsProvider` above it holds passes through unchanged, the actions,
 * model selection and streaming state included; only the messages, bookmarks,
 * draft, error and active ID are scoped to `id`.
 */
export function ScopedConversationProvider({
  conversationId: id,
  inheritedCount = 0,
  onTurnEnd,
  loadingLabel = 'Opening conversation…',
  errorLabel = 'Couldn’t open this conversation.',
  children,
}: {
  conversationId: string;
  /** How many leading messages a tangent inherited; its own thread starts after them. */
  inheritedCount?: number;
  /** Called each time a turn in this conversation has ended. */
  onTurnEnd?: () => void;
  loadingLabel?: string;
  errorLabel?: string;
  children: ReactNode;
}) {
  const api = useApi();
  const queryClient = useQueryClient();
  const parent = useConversationsStore(useShallow(wholeState));
  const messagesQuery = useQuery({ queryKey: conversationKeys.messages(id), queryFn: () => fetchMessages(id, api) });
  const detailQuery = useQuery({ queryKey: conversationKeys.detail(id), queryFn: () => fetchConversationDetail(id, api) });
  const bookmarksQuery = useQuery({ queryKey: conversationKeys.bookmarks(id), queryFn: () => fetchBookmarks(id, undefined, api) });
  const persisted = messagesQuery.data ?? EMPTY_MESSAGES;
  const bookmarks = bookmarksQuery.data ?? NO_BOOKMARKS;
  const metadata = useMemo(() => deriveMessageMetadata(persisted), [persisted]);
  const bookmarkMap = useMemo(() => new Map(bookmarks.map((bookmark) => [bookmark.messageId, bookmark])), [bookmarks]);
  const conversations = useMemo<Conversation[]>(
    () => (detailQuery.data ? [{ ...detailQuery.data, messages: persisted.slice(inheritedCount) }] : []),
    [detailQuery.data, inheritedCount, persisted],
  );
  const conversationsById = useMemo(
    () => new Map(conversations.map((conversation) => [conversation.id, conversation] as const)),
    [conversations],
  );
  const scopedQueryError = messagesQuery.error ?? detailQuery.error ?? bookmarksQuery.error;
  const scopedActionError = useConversationUiStore((state) => state.scopedErrors.get(id) ?? null);
  const [dismissedQueryError, setDismissedQueryError] = useState<unknown>(null);
  const [scopedComposerDraft, setScopedComposerDraft] = useState<{ conversationId: string; value: string } | null>(null);
  const composerDraft = scopedComposerDraft?.conversationId === id ? scopedComposerDraft.value : null;
  const setComposerDraft = useCallback(
    (value: string | null) => {
      if (value === null) {
        setScopedComposerDraft((current) => (current?.conversationId === id ? null : current));
        return;
      }
      setDraft(conversationDraftKey(id), value);
      setScopedComposerDraft({ conversationId: id, value });
    },
    [id],
  );
  const visibleScopedQueryError =
    scopedQueryError && scopedQueryError !== dismissedQueryError ? scopedQueryError : null;
  const handleClearScopedError = useCallback(() => {
    clearScopedError(id);
    if (scopedQueryError) {
      setDismissedQueryError(scopedQueryError);
    }
  }, [id, scopedQueryError]);
  useLayoutEffect(() => registerScopedConversation(id), [id]);
  const ownIds = useMemo(() => [id], [id]);
  const notifyTurnEnd = useCallback(() => onTurnEnd?.(), [onTurnEnd]);
  useTurnEnds(ownIds, notifyTurnEnd);
  useStopSpeechOnChange(id);

  useEffect(() => {
    if (!messagesQuery.data) return;
    conversationUiStore.setState((state) => {
      const optimisticMessages = reconcilePersistedMessages(state.optimisticMessages, id, messagesQuery.data!);
      return optimisticMessages === state.optimisticMessages ? state : { optimisticMessages };
    });
  }, [id, messagesQuery.data]);
  const scopedOptimisticMessages = useMemo(
    () => reconcilePersistedMessages(parent.optimisticMessages, id, persisted),
    [id, parent.optimisticMessages, persisted],
  );

  const scope = useMemo<ConversationsState>(() => {
    const draftKey = conversationDraftKey(id);
    return {
      ...parent,
      error: scopedActionError ?? visibleScopedQueryError?.message ?? null,
      clearError: handleClearScopedError,
      optimisticMessages: scopedOptimisticMessages,
      activeConversationId: id,
      conversations,
      conversationsById,
      lastMessageSources: metadata.sources,
      messageVerification: metadata.verification,
      messageRetrieval: metadata.retrieval,
      messageTurn: metadata.turn,
      messageBookmarks: bookmarks,
      messageBookmarkMap: bookmarkMap,
      composerDraft,
      setComposerDraft,
      sendMessage: (
        content,
        conversationId,
        toolPreferences,
        attachmentNames,
        attachmentDocumentIds,
        attachmentImages,
      ) =>
        parent.sendMessage(
          content,
          conversationId ?? id,
          toolPreferences,
          attachmentNames,
          attachmentDocumentIds,
          attachmentImages,
        ),
      cancelGeneration: (conversationId) => parent.cancelGeneration(conversationId ?? id),
      regenerateResponse: async (conversationId: string, options?: RegenerateOptions) => {
        const outcome = await parent.regenerateResponse(conversationId, options);
        if (outcome === 'failed') {
          const latest = queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(conversationId)) ?? persisted;
          const lastMessage = latest[latest.length - 1];
          const hasRestoredFailedUser = lastMessage?.role === 'user' && lastMessage.status === 'failed';
          if (!hasRestoredFailedUser) {
            setDraft(draftKey, [...persisted].reverse().find((message) => message.role === 'user')?.content ?? '');
          }
        }
        return outcome;
      },
    };
  }, [
    bookmarkMap,
    bookmarks,
    composerDraft,
    conversations,
    conversationsById,
    handleClearScopedError,
    id,
    metadata,
    parent,
    persisted,
    queryClient,
    scopedActionError,
    scopedOptimisticMessages,
    setComposerDraft,
    visibleScopedQueryError?.message,
  ]);

  if (messagesQuery.data && detailQuery.data) {
    return <ConversationSnapshotProvider value={scope} threadStartsAfter={persisted[inheritedCount - 1]?.id}>{children}</ConversationSnapshotProvider>;
  }
  if (messagesQuery.isError || detailQuery.isError || (detailQuery.isSuccess && !detailQuery.data)) return (
    <div role="alert" className="p-4 text-sm">
      <p>{errorLabel}</p>
      <button type="button" className="mt-2 text-accent underline" onClick={() => { void messagesQuery.refetch(); void detailQuery.refetch(); }}>Try again</button>
    </div>
  );
  return <p role="status" className="p-4 text-sm text-text-muted">{loadingLabel}</p>;
}

/**
 * A tangent's conversation, for the shared chat inside it. Only the view of
 * the controller changes: the chat reads this conversation without selecting
 * it, and every action and all streaming state still belong to the one
 * ConversationsProvider above both panels.
 */
export function TangentConversation({ conversationId, inheritedCount, onTurnEnd, children }: {
  conversationId: string;
  /** How many leading messages the tangent inherited; its own thread starts after them. */
  inheritedCount: number;
  /** Called each time a turn in this tangent has ended. */
  onTurnEnd?: () => void;
  children: ReactNode;
}) {
  return (
    <ScopedConversationProvider
      conversationId={conversationId}
      inheritedCount={inheritedCount}
      onTurnEnd={onTurnEnd}
      loadingLabel="Opening tangent…"
      errorLabel="Couldn’t open this tangent."
    >
      {children}
    </ScopedConversationProvider>
  );
}
