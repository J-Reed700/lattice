import { lazy, Suspense, useCallback, useRef, type ReactNode } from 'react';

import { createStore } from 'zustand/vanilla';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import {
  ConversationsStoreContextProvider,
  type ConversationsSnapshot,
} from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';

const ConversationsControllerBridge = lazy(async () => ({
  default: (await import('@/features/chat/controller/ConversationsControllerBridge'))
    .ConversationsControllerBridge,
}));

type AsyncMethodKeys<T> = {
  [K in keyof T]: T[K] extends (...args: never[]) => Promise<unknown> ? K : never;
}[keyof T];

function createDeferredState(
  getStore: () => ConversationsSnapshot,
  waitUntilReady: () => Promise<void>,
): ConversationsState {
  const ui = conversationUiStore.getState();

  function deferAsync<K extends AsyncMethodKeys<ConversationsState>>(key: K): ConversationsState[K] {
    return (async (...args: unknown[]) => {
      await waitUntilReady();
      const fn = getStore().getState()[key] as (...fnArgs: unknown[]) => Promise<unknown>;
      return fn(...args);
    }) as ConversationsState[K];
  }

  return {
    spaces: [],
    selectedSpaceId: ui.selectedSpaceId,
    filterMode: ui.filterMode,
    searchQuery: ui.searchQuery,
    conversations: [],
    messageBookmarks: [],
    messageBookmarkMap: new Map(),
    activeConversationId: ui.activeConversationId,
    isLoading: true,
    isLoadingBookmarks: false,
    inFlightGenerations: ui.inFlightGenerations,
    error: ui.error,
    optimisticMessages: ui.optimisticMessages,
    lastMessageSources: new Map(),
    messageVerification: new Map(),
    messageRetrieval: new Map(),
    messageTurn: new Map(),
    liveRetrieval: ui.liveRetrieval,
    liveSteps: ui.liveSteps,
    liveModel: ui.liveModel,
    composerDraft: ui.composerDraft,
    linkedDocumentsByConversationId: new Map(),
    webSourcesByConversationId: new Map(),
    documentSpaceMembershipsByDocumentId: new Map(),

    loadSpaces: deferAsync('loadSpaces'),
    setSelectedSpace: (spaceId) => {
      const changed = conversationUiStore.getState().selectedSpaceId !== spaceId;
      conversationUiStore.setState(
        changed ? { selectedSpaceId: spaceId, activeConversationId: null } : { selectedSpaceId: spaceId },
      );
      getStore().setState(
        changed ? { selectedSpaceId: spaceId, activeConversationId: null } : { selectedSpaceId: spaceId },
      );
    },
    setFilterMode: (filterMode) => {
      conversationUiStore.setState({ filterMode });
      getStore().setState({ filterMode });
    },
    setSearchQuery: (searchQuery) => {
      conversationUiStore.setState({ searchQuery });
      getStore().setState({ searchQuery });
    },
    loadConversations: deferAsync('loadConversations'),
    loadMessageBookmarks: deferAsync('loadMessageBookmarks'),
    createConversation: deferAsync('createConversation'),
    setConversationModelChoice: deferAsync('setConversationModelChoice'),
    setConversationSaved: deferAsync('setConversationSaved'),
    setConversationBookmarked: deferAsync('setConversationBookmarked'),
    setConversationPinned: deferAsync('setConversationPinned'),
    setConversationArchived: deferAsync('setConversationArchived'),
    renameConversation: deferAsync('renameConversation'),
    bookmarkMessage: deferAsync('bookmarkMessage'),
    unbookmarkMessage: deferAsync('unbookmarkMessage'),
    moveConversationToSpace: deferAsync('moveConversationToSpace'),
    loadConversationLinkedDocuments: deferAsync('loadConversationLinkedDocuments'),
    loadConversationWebSources: deferAsync('loadConversationWebSources'),
    addConversationWebSource: deferAsync('addConversationWebSource'),
    removeConversationWebSource: deferAsync('removeConversationWebSource'),
    removeConversationLinkedDocument: deferAsync('removeConversationLinkedDocument'),
    loadDocumentSpaceMemberships: deferAsync('loadDocumentSpaceMemberships'),
    setDocumentSpaceMembership: deferAsync('setDocumentSpaceMembership'),
    selectConversation: deferAsync('selectConversation'),
    sendMessage: deferAsync('sendMessage'),
    retryFailedMessage: deferAsync('retryFailedMessage'),
    regenerateResponse: deferAsync('regenerateResponse'),
    truncateAfter: deferAsync('truncateAfter'),
    forkConversation: deferAsync('forkConversation'),
    continueInNewConversation: deferAsync('continueInNewConversation'),
    compactConversation: deferAsync('compactConversation'),
    setComposerDraft: (composerDraft) => {
      conversationUiStore.setState({ composerDraft });
      getStore().setState({ composerDraft });
    },
    cancelGeneration: deferAsync('cancelGeneration'),
    deleteMessage: deferAsync('deleteMessage'),
    deleteConversation: deferAsync('deleteConversation'),
    dismissFailedMessage: (tempId) => {
      const next = new Map(conversationUiStore.getState().optimisticMessages);
      next.delete(tempId);
      conversationUiStore.setState({ optimisticMessages: next });
      getStore().setState({ optimisticMessages: next });
    },
    clearError: () => {
      conversationUiStore.setState({ error: null });
      getStore().setState({ error: null });
    },
  };
}

/**
 * Provides the root conversation store immediately while loading the full chat
 * controller in a lazy sibling chunk. Keeps the entire chat controller graph
 * (streaming lifecycle, metadata/Zod schemas, actions) out of the initial JS
 * bundle without suspending or delaying the initial render.
 */
export function DeferredConversationsProvider({ children }: { children: ReactNode }) {
  const readyRef = useRef<{ promise: Promise<void>; resolve: () => void; settled: boolean } | null>(null);
  if (!readyRef.current) {
    let resolve!: () => void;
    const promise = new Promise<void>((res) => {
      resolve = res;
    });
    readyRef.current = { promise, resolve, settled: false };
  }

  const storeRef = useRef<ConversationsSnapshot | null>(null);
  if (!storeRef.current) {
    storeRef.current = createStore<ConversationsState>(() =>
      createDeferredState(
        () => storeRef.current!,
        () => readyRef.current!.promise,
      ),
    );
  }

  const markReady = useCallback(() => {
    const gate = readyRef.current;
    if (gate && !gate.settled) {
      gate.settled = true;
      gate.resolve();
    }
  }, []);

  return (
    <ConversationsStoreContextProvider store={storeRef.current}>
      <Suspense fallback={null}>
        <ConversationsControllerBridge store={storeRef.current} onReady={markReady} />
      </Suspense>
      {children}
    </ConversationsStoreContextProvider>
  );
}
