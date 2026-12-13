import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { MessageSquarePlus, PanelLeft } from 'lucide-react';
import { useLocation, useSearchParams } from 'react-router';

import { IconButton } from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import { ChatPanel } from '@/features/chat/components/ChatPanel';
import { ConversationSidebar } from '@/features/chat/components/ConversationSidebar';
import { ConversationSpotlight } from '@/features/chat/components/ConversationSpotlight';
import { fetchDocumentFileName, useLinkDocumentToSpaceMutation } from '@/features/chat/hooks/useDocumentLinkRequest';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import { ReaderPane } from '@/features/reading/components/ReaderPane';
import { useReaderRoom } from '@/features/reading/hooks/useReaderRoom';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';
import { useStopSpeechOnChange } from '@/features/speech/hooks/useSpeech';
import { isBoundChat } from '@/shared/conversations/boundChats';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { NEW_ITEM_EVENT } from '@/shared/newItemEvent';
import { toast } from '@/stores/toastStore';
import type { Conversation } from '@/types/conversation';
import { scrollToMessage } from '@/utils/chatMessageNavigation';
import { createDefaultConversationTitle } from '@/utils/conversationTitles';

const SIDEBAR_COLLAPSED_KEY = 'chat.sidebar.collapsed';

function readSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === '1';
  } catch {
    return false;
  }
}

function writeSidebarCollapsed(value: boolean): void {
  try {
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, value ? '1' : '0');
  } catch {
    // Preference only.
  }
}

export function ChatView() {
  const api = useApi();
  const queryClient = useQueryClient();
  const loadConversations = useConversationsStore((state) => state.loadConversations);
  const loadSpaces = useConversationsStore((state) => state.loadSpaces);
  const setSelectedSpace = useConversationsStore((state) => state.setSelectedSpace);
  const selectConversation = useConversationsStore((state) => state.selectConversation);
  const createConversation = useConversationsStore((state) => state.createConversation);
  const activeConversationId = useConversationsStore((state) => state.activeConversationId);
  const conversations = useConversationsStore((state) => state.conversations);
  const setComposerDraft = useConversationsStore((state) => state.setComposerDraft);
  const loadConversationLinkedDocuments = useConversationsStore(
    (state) => state.loadConversationLinkedDocuments,
  );
  useStopSpeechOnChange(activeConversationId);
  const { fetchDownloadedModels } = useDownloadedModels();
  const { mutateAsync: linkDocumentToSpace } = useLinkDocumentToSpaceMutation();
  const [isSpotlightOpen, setIsSpotlightOpen] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(readSidebarCollapsed);
  const [searchParams, setSearchParams] = useSearchParams();
  const location = useLocation();
  const selectingConversationRef = useRef<string | null>(null);
  const creatingRef = useRef(false);
  const rowRef = useRef<HTMLDivElement>(null);
  /**
   * How much room the chat and the docked reader have between them: the row
   * minus the conversation sidebar, which is its first child.
   */
  const row = useReaderRoom(
    rowRef,
    (element) => element.firstElementChild?.getBoundingClientRect().width ?? 0,
    [sidebarCollapsed],
  );
  /** A `?documentId=` request waiting for the conversation it belongs to. */
  const [pendingDocumentLink, setPendingDocumentLink] = useState<{
    documentId: string;
    skipConversationId: string | null;
  } | null>(null);

  const loadData = useEffectEvent(async () => {
    await Promise.all([loadSpaces(), fetchDownloadedModels()]);
    await loadConversations();
  });

  useEffect(() => {
    void loadData();
  }, []); // Load once on mount only

  useEffect(() => {
    writeSidebarCollapsed(sidebarCollapsed);
  }, [sidebarCollapsed]);

  // Chat never shows a bound chat: an Explorer thread would be continued
  // without its folder, and a tutor chat lives in its course. Coming back
  // lands on the newest Chat conversation instead, or on none.
  const activeConversation = conversations.find((conversation) => conversation.id === activeConversationId);
  const activeIsBound = Boolean(activeConversation && isBoundChat(activeConversation));
  useEffect(() => {
    if (!activeIsBound) return;
    const next = conversations.find((conversation) => !isBoundChat(conversation));
    if (next) void selectConversation(next.id);
    else conversationUiStore.setState({ activeConversationId: null });
  }, [activeIsBound, conversations, selectConversation]);

  const handleNewConversation = useCallback(async () => {
    if (creatingRef.current) return;
    creatingRef.current = true;
    try {
      await createConversation(createDefaultConversationTitle());
    } catch {
      // Errors surface through the conversations store.
    } finally {
      creatingRef.current = false;
    }
  }, [createConversation]);

  // ⌘N (RootLayout) and `?new=1` deep links both start a conversation here.
  useEffect(() => {
    const onNew = () => {
      void handleNewConversation();
    };
    window.addEventListener(NEW_ITEM_EVENT, onNew);
    return () => window.removeEventListener(NEW_ITEM_EVENT, onNew);
  }, [handleNewConversation]);

  useEffect(() => {
    const requestedSpaceId = searchParams.get('spaceId');
    if (!requestedSpaceId) return;
    const next = new URLSearchParams(searchParams);
    next.delete('spaceId');
    setSearchParams(next, { replace: true });
    const targetSpaceId = requestedSpaceId === 'all' ? null : requestedSpaceId;
    setSelectedSpace(targetSpaceId);
    void loadConversations({ spaceId: targetSpaceId });
  }, [loadConversations, searchParams, setSearchParams, setSelectedSpace]);

  useEffect(() => {
    if (searchParams.get('new') !== '1') return;
    const next = new URLSearchParams(searchParams);
    next.delete('new');
    setSearchParams(next, { replace: true });
    void handleNewConversation();
  }, [handleNewConversation, searchParams, setSearchParams]);

  // `?documentId=` and the `quote` in router state — the contract for "Ask about this" from the
  // Library and reading surfaces both open conversations here.
  // Reading the params and acting on them are two steps on purpose. `?new=1`
  // starts a conversation asynchronously, so at the moment the params are read
  // `activeConversationId` is still the *previous* conversation (or null).
  // Linking there would attach the document to the wrong thread, or drop it
  // silently — the params are consumed either way. So the request is parked
  // until a conversation that is not the one we started from is open.
  useEffect(() => {
    const requestedDocumentId = searchParams.get('documentId');
    const state: unknown = location.state;
    const requestedQuote =
      state && typeof state === 'object' && 'quote' in state && typeof state.quote === 'string' && state.quote
        ? state.quote
        : null;
    if (!requestedDocumentId && !requestedQuote) return;

    const startedNewConversation = searchParams.get('new') === '1';
    const next = new URLSearchParams(searchParams);
    next.delete('documentId');
    // `new` too: this effect runs after the `?new=1` one in the same commit and
    // its write lands last, so leaving `new` in would put it back in the URL
    // and start a second conversation on the next render.
    next.delete('new');
    setSearchParams(next, { replace: true, state: null });

    if (requestedQuote) {
      if (requestedQuote.trim()) {
        const quoted = requestedQuote
          .split('\n')
          .map((line) => `> ${line}`)
          .join('\n');
        setComposerDraft(`${quoted}\n\n`);
      }
    }

    if (!requestedDocumentId) return;
    setPendingDocumentLink({
      documentId: requestedDocumentId,
      // Non-null only when a fresh conversation is on its way.
      skipConversationId: startedNewConversation ? activeConversationId ?? null : null,
    });
  }, [activeConversationId, location.state, searchParams, setComposerDraft, setSearchParams]);

  useEffect(() => {
    if (!pendingDocumentLink || !activeConversationId) return;
    if (
      pendingDocumentLink.skipConversationId !== null &&
      pendingDocumentLink.skipConversationId === activeConversationId
    ) {
      // The new conversation has not landed yet; wait for it.
      return;
    }

    const { documentId } = pendingDocumentLink;
    // Cleared first: this effect re-runs on `conversations`, and the work
    // must happen exactly once.
    setPendingDocumentLink(null);

    void (async () => {
      const conversationId = activeConversationId;
      const conversation = conversations.find((item) => item.id === conversationId);
      const spaceId = conversation?.spaceId ?? GENERAL_SPACE_ID;

      // Space membership is the one scoping lever the backend enforces, so
      // that is what we set. No space is created here: silently narrowing
      // every future answer in a thread is not something a URL should do.
      const linked = await linkDocumentToSpace({ documentId, spaceId });
      if (!linked.ok) {
        toast.error("Couldn't attach that document", { message: linked.error });
        return;
      }
      await loadConversationLinkedDocuments(conversationId);

      const fileName = await fetchDocumentFileName(documentId, api);
      if (!fileName) return;
      // Only claim scoping when retrieval really is scoped.
      toast.success(
        spaceId === GENERAL_SPACE_ID ? `Asking about ${fileName}.` : `Scoped to ${fileName}.`
      );
    })();
  }, [activeConversationId, api, conversations, linkDocumentToSpace, loadConversationLinkedDocuments, pendingDocumentLink]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = event.metaKey || event.ctrlKey;
      // Shift is required: plain Mod+K belongs to the global command palette.
      if (mod && event.shiftKey && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setIsSpotlightOpen((open) => !open);
        return;
      }
      if (mod && !event.shiftKey && event.key === '\\') {
        event.preventDefault();
        setSidebarCollapsed((value) => !value);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  useEffect(() => {
    const requestedConversationId = searchParams.get('conversationId');
    if (!requestedConversationId) return;
    if (activeConversationId === requestedConversationId) return;
    if (selectingConversationRef.current === requestedConversationId) return;

    selectingConversationRef.current = requestedConversationId;
    void selectConversation(requestedConversationId).finally(() => {
      const detail = queryClient.getQueryData<Conversation>(conversationKeys.detail(requestedConversationId));
      if (detail?.tangentParentId) {
        const nextParams = new URLSearchParams(searchParams);
        nextParams.set('conversationId', detail.tangentParentId);
        setSearchParams(nextParams, { replace: true });
      }
      if (selectingConversationRef.current === requestedConversationId) {
        selectingConversationRef.current = null;
      }
    });
  }, [activeConversationId, queryClient, searchParams, selectConversation, setSearchParams]);

  useEffect(() => {
    const requestedConversationId = searchParams.get('conversationId');
    const requestedMessageId = searchParams.get('messageId');
    if (!requestedConversationId || requestedMessageId) return;
    if (activeConversationId !== requestedConversationId) return;

    const nextParams = new URLSearchParams(searchParams);
    nextParams.delete('conversationId');
    setSearchParams(nextParams, { replace: true });
  }, [activeConversationId, searchParams, setSearchParams]);

  useEffect(() => {
    const requestedConversationId = searchParams.get('conversationId');
    const requestedMessageId = searchParams.get('messageId');
    if (!requestedConversationId || !requestedMessageId) return;
    if (activeConversationId !== requestedConversationId) return;

    // The deep link is consumed either way: left in the URL, a back-navigation
    // or a re-render would jump the reader away from wherever they have since
    // scrolled to.
    return scrollToMessage(requestedMessageId, {
      onSettled: () => {
        const nextParams = new URLSearchParams(searchParams);
        nextParams.delete('conversationId');
        nextParams.delete('messageId');
        setSearchParams(nextParams, { replace: true });
      },
    });
  }, [activeConversationId, searchParams, setSearchParams]);

  return (
    <div ref={rowRef} className="flex h-full min-h-0 w-full min-w-0 overflow-hidden">
      {sidebarCollapsed ? (
        <aside className="flex h-full w-12 shrink-0 flex-col items-center gap-1 border-r border-border-subtle bg-surface-sunken/70 py-2">
          <IconButton label="Show sidebar" shortcut="⌘\" tooltipSide="right" onClick={() => setSidebarCollapsed(false)}>
            <PanelLeft />
          </IconButton>
          <IconButton label="New conversation" shortcut="⌘N" tooltipSide="right" onClick={() => void handleNewConversation()}>
            <MessageSquarePlus />
          </IconButton>
        </aside>
      ) : (
        <ConversationSidebar onCollapse={() => setSidebarCollapsed(true)} />
      )}
      <ChatPanel showErrorBanner={sidebarCollapsed} showHeaderTitle />
      <ReaderPane rowWidth={row.width} availableWidth={row.available} resetKey={activeConversationId} />
      <ConversationSpotlight isOpen={isSpotlightOpen} onClose={() => setIsSpotlightOpen(false)} />
    </div>
  );
}
