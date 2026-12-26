import { useCallback, useEffect, useMemo, useState } from 'react';

import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { useShallow } from 'zustand/react/shallow';

import { useApi } from '@/contexts/ApiContext';
import { conversationUiStore, useConversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { spacesQueryOptions } from '@/features/spaces/api/queries';
import { conversationKeys, type ConversationListParams } from '@/shared/conversations/conversationKeys';
import type {
  ConversationsState,
} from '@/shared/conversations/conversationsStore.types';
import { fetchMemberships } from '@/shared/conversations/memberships';
import type { Conversation } from '@/types/conversation';

import { createConversationLifecycleRegistry } from './lifecycleRegistry';
import { deriveMessageMetadata } from './messageMetadata';
import { reconcilePersistedMessages } from './optimisticMessages';
import { MAX_OBSERVED_CONVERSATIONS, MAX_OBSERVED_MEMBERSHIPS, useConversationActions } from './useConversationActions';
import { useConversationTurnLifecycle } from './useConversationTurnLifecycle';
import { fetchBookmarks, fetchConversationDetail, fetchConversationList, fetchLinkedDocuments, fetchMessages, fetchWebSources } from '../api/conversationQueryData';

export { conversationKeys } from '@/shared/conversations/conversationKeys';
export { MAX_OBSERVED_CONVERSATIONS, MAX_OBSERVED_MEMBERSHIPS } from './useConversationActions';

export function useConversationsController(): ConversationsState {
  const api = useApi();
  const queryClient = useQueryClient();
  const lifecycle = useMemo(createConversationLifecycleRegistry, []);
  const addRequestedId = useCallback((
    field:
      | 'requestedLinkedConversationIds'
      | 'requestedWebSourceConversationIds'
      | 'requestedMembershipDocumentIds',
    id: string
  ): void => {
    conversationUiStore.setState(state => {
      const next = new Set(state[field]);
      // Re-inserting moves the id to the newest end, so the set is an LRU.
      next.delete(id);
      next.add(id);
      // Membership panels also outlive the documents that requested them unless
      // evicted. Removing the observer lets React Query reclaim inactive data.
      const capacity = field === 'requestedMembershipDocumentIds'
        ? MAX_OBSERVED_MEMBERSHIPS
        : MAX_OBSERVED_CONVERSATIONS;
      for (const oldest of next) {
        if (next.size <= capacity) break;
        next.delete(oldest);
      }
      return { [field]: next };
    });
  }, []);
  // Select only query-driving and low-frequency UI fields so high-frequency
  // streaming updates (`optimisticMessages`, `liveRetrieval`, `liveSteps`,
  // `liveModel`) do not re-render the root controller or re-evaluate queries.
  const ui = useConversationUiStore(useShallow(state => ({
    selectedSpaceId: state.selectedSpaceId,
    filterMode: state.filterMode,
    searchQuery: state.searchQuery,
    activeConversationId: state.activeConversationId,
    inFlightGenerations: state.inFlightGenerations,
    error: state.error,
    composerDraft: state.composerDraft,
    requestedLinkedConversationIds: state.requestedLinkedConversationIds,
    requestedWebSourceConversationIds: state.requestedWebSourceConversationIds,
    requestedMembershipDocumentIds: state.requestedMembershipDocumentIds,
  })));
  const listParams = useMemo<ConversationListParams>(() => ({
    spaceId: ui.selectedSpaceId,
    filterMode: ui.filterMode,
    searchQuery: ui.searchQuery,
  }), [ui.filterMode, ui.searchQuery, ui.selectedSpaceId]);

  const spacesQuery = useQuery(spacesQueryOptions(api));
  const conversationsQuery = useQuery({
    queryKey: conversationKeys.list(listParams),
    queryFn: () => fetchConversationList(listParams, api),
    staleTime: 15_000,
  });
  const activeId = ui.activeConversationId;
  const detailQuery = useQuery({
    queryKey: conversationKeys.detail(activeId ?? ''),
    queryFn: () => fetchConversationDetail(activeId!, api),
    enabled: Boolean(activeId),
    staleTime: 30_000,
  });
  const messagesQuery = useQuery({
    queryKey: conversationKeys.messages(activeId ?? ''),
    queryFn: () => fetchMessages(activeId!, api),
    enabled: Boolean(activeId),
    staleTime: 10_000,
  });
  useEffect(() => () => lifecycle.cleanupAll(), [lifecycle]);
  useEffect(() => {
    if (!activeId || !messagesQuery.data) return;
    conversationUiStore.setState(state => {
      const optimisticMessages = reconcilePersistedMessages(state.optimisticMessages, activeId, messagesQuery.data!);
      return optimisticMessages === state.optimisticMessages ? state : { optimisticMessages };
    });
  }, [activeId, messagesQuery.data]);
  const bookmarksQuery = useQuery({
    queryKey: conversationKeys.bookmarks(activeId ?? ''),
    queryFn: () => fetchBookmarks(activeId!, undefined, api),
    enabled: Boolean(activeId),
    staleTime: 10_000,
  });

  const linkedIds = useMemo(
    () => [...ui.requestedLinkedConversationIds].sort(),
    [ui.requestedLinkedConversationIds]
  );
  const webSourceIds = useMemo(
    () => [...ui.requestedWebSourceConversationIds].sort(),
    [ui.requestedWebSourceConversationIds]
  );
  const membershipIds = useMemo(
    () => [...ui.requestedMembershipDocumentIds].sort(),
    [ui.requestedMembershipDocumentIds]
  );
  const linkedQueries = useQueries({
    queries: linkedIds.map(id => ({
      queryKey: conversationKeys.linkedDocuments(id),
      queryFn: () => fetchLinkedDocuments(id, api),
      staleTime: 10_000,
    })),
  });
  const webSourceQueries = useQueries({
    queries: webSourceIds.map(id => ({
      queryKey: conversationKeys.webSources(id),
      queryFn: () => fetchWebSources(id, api),
      staleTime: 10_000,
    })),
  });
  const membershipQueries = useQueries({
    queries: membershipIds.map(id => ({
      queryKey: conversationKeys.memberships(id),
      queryFn: () => fetchMemberships(id, api),
      staleTime: 10_000,
    })),
  });

  const conversations = useMemo<Conversation[]>(() => {
    const list = [...(conversationsQuery.data ?? [])];
    if (activeId && detailQuery.data && !detailQuery.data.tangentParentId && !list.some(item => item.id === activeId)) {
      list.unshift(detailQuery.data);
    }
    return list.map(conversation => conversation.id === activeId
      ? {
          ...conversation,
          messages: messagesQuery.data ?? [],
          // The explorer list query does not carry the compaction record, so the
          // active row takes it from the detail read; without this the divider
          // vanishes on reload even though the summary is still applied.
          compaction: detailQuery.data?.compaction ?? conversation.compaction,
          // The detail read is the one a model change rewrites first.
          modelChoice: detailQuery.data?.modelChoice ?? conversation.modelChoice,
        }
      : conversation);
  }, [activeId, conversationsQuery.data, detailQuery.data, messagesQuery.data]);
  const conversationsById = useMemo(
    () => new Map(conversations.map(conversation => [conversation.id, conversation] as const)),
    [conversations],
  );
  const messageBookmarks = useMemo(
    () => bookmarksQuery.data ?? [],
    [bookmarksQuery.data]
  );
  const messageBookmarkMap = useMemo(
    () => new Map(messageBookmarks.map(bookmark => [bookmark.messageId, bookmark] as const)),
    [messageBookmarks]
  );
  const messageMetadata = useMemo(
    () => deriveMessageMetadata(messagesQuery.data ?? []),
    [messagesQuery.data]
  );
  const linkedDocumentsByConversationId = useMemo(
    () => new Map(linkedIds.map((id, index) => [id, linkedQueries[index]?.data ?? []] as const)),
    [linkedIds, linkedQueries]
  );
  const webSourcesByConversationId = useMemo(
    () => new Map(webSourceIds.map((id, index) => [id, webSourceQueries[index]?.data ?? []] as const)),
    [webSourceIds, webSourceQueries]
  );
  const documentSpaceMembershipsByDocumentId = useMemo(
    () => new Map(membershipIds.map((id, index) => [id, membershipQueries[index]?.data ?? []] as const)),
    [membershipIds, membershipQueries]
  );

  const actions = useConversationActions({ queryClient, addRequestedId, lifecycle });
  const {
    invalidateLists, loadSpaces, setSelectedSpace, setFilterMode, setSearchQuery,
    loadConversations, loadMessageBookmarks, createConversation, setConversationModelChoice,
    setConversationSaved, setConversationBookmarked, setConversationPinned,
    setConversationArchived, renameConversation, bookmarkMessage, unbookmarkMessage,
    moveConversationToSpace, loadConversationLinkedDocuments, loadConversationWebSources,
    addConversationWebSource, removeConversationWebSource, removeConversationLinkedDocument,
    loadDocumentSpaceMemberships, setDocumentSpaceMembership, selectConversation,
    truncateAfter, forkConversation, continueInNewConversation, compactConversation, cancelCompaction,
    deleteMessage, deleteConversation, dismissFailedMessage, setComposerDraft, clearError,
  } = actions;
  const { sendMessage, retryFailedMessage, regenerateResponse, cancelGeneration } = useConversationTurnLifecycle({
    queryClient, invalidateLists, addRequestedId, lifecycle,
  });

  const conversationsUnavailable = conversationsQuery.isError && conversationsQuery.data === undefined;
  const queryError = conversationsQuery.error ?? spacesQuery.error ?? messagesQuery.error ?? bookmarksQuery.error;
  const [dismissedQueryError, setDismissedQueryError] = useState<unknown>(null);
  const visibleQueryError = queryError && queryError !== dismissedQueryError ? queryError : null;
  const clearVisibleError = useCallback(() => {
    clearError();
    if (queryError) {
      setDismissedQueryError(queryError);
    }
  }, [clearError, queryError]);

  return useMemo<ConversationsState>(() => {
    const liveUi = conversationUiStore.getState();
    const optimisticMessages = activeId && messagesQuery.data
      ? reconcilePersistedMessages(liveUi.optimisticMessages, activeId, messagesQuery.data)
      : liveUi.optimisticMessages;
    return {
      spaces: spacesQuery.data ?? [],
      selectedSpaceId: ui.selectedSpaceId,
      filterMode: ui.filterMode,
      searchQuery: ui.searchQuery,
      conversations,
      conversationsById,
      messageBookmarks,
      messageBookmarkMap,
      activeConversationId: ui.activeConversationId,
      isLoading: conversationsQuery.isLoading || messagesQuery.isLoading,
      conversationsUnavailable,
      isLoadingBookmarks: bookmarksQuery.isLoading,
      inFlightGenerations: ui.inFlightGenerations,
      error: ui.error ?? visibleQueryError?.message ?? null,
      optimisticMessages,
      lastMessageSources: messageMetadata.sources,
      messageVerification: messageMetadata.verification,
      messageRetrieval: messageMetadata.retrieval,
      messageTurn: messageMetadata.turn,
      liveRetrieval: liveUi.liveRetrieval,
      liveSteps: liveUi.liveSteps,
      liveModel: liveUi.liveModel,
      composerDraft: ui.composerDraft,
      linkedDocumentsByConversationId,
      webSourcesByConversationId,
      documentSpaceMembershipsByDocumentId,
      loadSpaces,
      setSelectedSpace,
      setFilterMode,
      setSearchQuery,
      loadConversations,
      loadMessageBookmarks,
      createConversation,
      setConversationModelChoice,
      setConversationSaved,
      setConversationBookmarked,
      setConversationPinned,
      setConversationArchived,
      renameConversation,
      bookmarkMessage,
      unbookmarkMessage,
      moveConversationToSpace,
      loadConversationLinkedDocuments,
      loadConversationWebSources,
      addConversationWebSource,
      removeConversationWebSource,
      removeConversationLinkedDocument,
      loadDocumentSpaceMemberships,
      setDocumentSpaceMembership,
      selectConversation,
      sendMessage,
      retryFailedMessage,
      regenerateResponse,
      truncateAfter,
      forkConversation,
      continueInNewConversation,
      compactConversation,
      cancelCompaction,
      setComposerDraft,
      cancelGeneration,
      deleteMessage,
      deleteConversation,
      dismissFailedMessage,
      clearError: clearVisibleError,
    };
  }, [
    activeId, addConversationWebSource, bookmarkMessage, bookmarksQuery.isLoading, cancelCompaction, cancelGeneration,
    clearVisibleError, compactConversation, continueInNewConversation, conversations, conversationsById,
    conversationsQuery.isLoading, conversationsUnavailable,
    createConversation, deleteConversation, dismissFailedMessage, setConversationModelChoice,
    deleteMessage, documentSpaceMembershipsByDocumentId, linkedDocumentsByConversationId,
    loadConversationLinkedDocuments, loadConversationWebSources, loadConversations,
    loadDocumentSpaceMemberships, loadMessageBookmarks, loadSpaces, messageBookmarkMap,
    messageBookmarks, messageMetadata.retrieval, messageMetadata.sources,
    messageMetadata.turn, messageMetadata.verification, messagesQuery.data, messagesQuery.isLoading,
    moveConversationToSpace, visibleQueryError?.message, regenerateResponse, retryFailedMessage,
    removeConversationLinkedDocument,
    removeConversationWebSource, renameConversation, selectConversation, sendMessage,
    setComposerDraft, setConversationArchived, setConversationBookmarked, setConversationPinned,
    setConversationSaved, setDocumentSpaceMembership, setFilterMode, setSearchQuery,
    setSelectedSpace, spacesQuery.data, truncateAfter, forkConversation,
    ui.activeConversationId, ui.composerDraft, ui.error, ui.filterMode,
    ui.inFlightGenerations, ui.searchQuery,
    ui.selectedSpaceId, unbookmarkMessage, webSourcesByConversationId,
  ]);
}
