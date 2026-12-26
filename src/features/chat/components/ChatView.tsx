import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { MessageSquarePlus, PanelLeft } from 'lucide-react';
import { useLocation, useSearchParams } from 'react-router';

import { IconButton } from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import { ChatPanel } from '@/features/chat/components/ChatPanel';
import { ConversationSidebar } from '@/features/chat/components/ConversationSidebar';
import { ConversationSpotlight } from '@/features/chat/components/ConversationSpotlight';
import type { CreateFlashcardsAction } from '@/features/chat/components/sidebar/ConversationList';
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

function formatQuotedDraft(quote: string): string {
  const quoted = quote
    .split('\n')
    .map((line) => `> ${line}`)
    .join('\n');
  return `${quoted}\n\n`;
}

interface PendingConversationRequest {
  requestId: number;
  awaitingCreate: boolean;
  skipConversationId: string | null;
  targetConversationId: string | null;
}

function isRequestReady(request: PendingConversationRequest, activeConversationId: string | null): boolean {
  if (request.awaitingCreate || !activeConversationId) return false;
  if (request.targetConversationId !== null) {
    return activeConversationId === request.targetConversationId;
  }
  if (request.skipConversationId !== null && request.skipConversationId === activeConversationId) {
    return false;
  }
  return true;
}

interface ChatViewProps {
  createFlashcards: CreateFlashcardsAction;
}

export function ChatView({ createFlashcards }: ChatViewProps) {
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
  const pendingRequestIdRef = useRef(0);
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
  const [pendingDocumentLink, setPendingDocumentLink] = useState<(PendingConversationRequest & {
    documentId: string;
  }) | null>(null);
  /** A `location.state.quote` waiting for a `?new=1` conversation to land. */
  const [pendingQuote, setPendingQuote] = useState<(PendingConversationRequest & {
    draft: string;
  }) | null>(null);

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
  const activeConversation =
    conversations.find((conversation) => conversation.id === activeConversationId) ??
    (activeConversationId
      ? queryClient.getQueryData<Conversation>(conversationKeys.detail(activeConversationId))
      : undefined);
  const activeIsBound = Boolean(activeConversation && isBoundChat(activeConversation));
  useEffect(() => {
    if (!activeIsBound) return;
    if (activeConversationId) {
      setSearchParams(
        (prev) => {
          if (prev.get('conversationId') !== activeConversationId) return prev;
          const nextParams = new URLSearchParams(prev);
          nextParams.delete('conversationId');
          nextParams.delete('messageId');
          return nextParams;
        },
        { replace: true },
      );
    }
    const next = conversations.find((conversation) => !isBoundChat(conversation));
    if (next) void selectConversation(next.id);
    else conversationUiStore.setState({ activeConversationId: null });
  }, [activeConversationId, activeIsBound, conversations, selectConversation, setSearchParams]);

  const handleNewConversation = useCallback(async (): Promise<{ ok: boolean; conversationId?: string }> => {
    if (creatingRef.current) return { ok: false };
    creatingRef.current = true;
    try {
      const conversationId = await createConversation(createDefaultConversationTitle());
      return { ok: true, conversationId: typeof conversationId === 'string' && conversationId ? conversationId : undefined };
    } catch {
      // Errors surface through the conversations store.
      return { ok: false };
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

  // `?new=1`, `?documentId=` and the `quote` in router state — the contract for
  // "Ask about this" from the Library and reading surfaces both open
  // conversations here.
  // Reading the params and acting on them are two steps on purpose. `?new=1`
  // starts a conversation asynchronously, so at the moment the params are read
  // `activeConversationId` is still the *previous* conversation (or null).
  // Writing the quote or linking immediately would clobber the previous thread's
  // draft, drop the quote, or attach the document to the wrong thread — so both
  // requests are parked until the new conversation resolves and becomes active,
  // and cleared if creation fails so they never hijack a later click.
  useEffect(() => {
    const startedNewConversation = searchParams.get('new') === '1';
    const requestedDocumentId = searchParams.get('documentId');
    const state: unknown = location.state;
    const requestedQuote =
      state && typeof state === 'object' && 'quote' in state && typeof state.quote === 'string' && state.quote
        ? state.quote
        : null;
    if (!startedNewConversation && !requestedDocumentId && !requestedQuote) return;

    const next = new URLSearchParams(searchParams);
    next.delete('new');
    next.delete('documentId');
    // Both effects start from the same params, and the later write wins: left
    // in, this one would put back the space the effect above just took out.
    next.delete('spaceId');
    setSearchParams(next, requestedQuote ? { replace: true, state: null } : { replace: true });

    const formattedQuote = requestedQuote?.trim() ? formatQuotedDraft(requestedQuote) : null;
    const requestId = ++pendingRequestIdRef.current;

    if (!startedNewConversation) {
      if (formattedQuote) {
        setComposerDraft(formattedQuote);
      }
      if (requestedDocumentId) {
        setPendingDocumentLink({
          documentId: requestedDocumentId,
          requestId,
          awaitingCreate: false,
          skipConversationId: null,
          targetConversationId: null,
        });
      }
      return;
    }

    const skipConversationId = activeConversationId ?? null;
    if (formattedQuote) {
      setPendingQuote({
        draft: formattedQuote,
        requestId,
        awaitingCreate: true,
        skipConversationId,
        targetConversationId: null,
      });
    }
    if (requestedDocumentId) {
      setPendingDocumentLink({
        documentId: requestedDocumentId,
        requestId,
        awaitingCreate: true,
        skipConversationId,
        targetConversationId: null,
      });
    }

    void handleNewConversation().then((outcome) => {
      if (!outcome.ok) {
        setPendingQuote((current) => (current?.requestId === requestId ? null : current));
        setPendingDocumentLink((current) => (current?.requestId === requestId ? null : current));
        return;
      }
      const targetConversationId = outcome.conversationId ?? null;
      setPendingQuote((current) =>
        current?.requestId === requestId ? { ...current, awaitingCreate: false, targetConversationId } : current,
      );
      setPendingDocumentLink((current) =>
        current?.requestId === requestId ? { ...current, awaitingCreate: false, targetConversationId } : current,
      );
    });
  }, [activeConversationId, handleNewConversation, location.state, searchParams, setComposerDraft, setSearchParams]);

  useEffect(() => {
    if (!pendingQuote || !isRequestReady(pendingQuote, activeConversationId)) return;
    const { draft } = pendingQuote;
    setPendingQuote(null);
    setComposerDraft(draft);
  }, [activeConversationId, pendingQuote, setComposerDraft]);

  useEffect(() => {
    if (!pendingDocumentLink || !activeConversationId || !isRequestReady(pendingDocumentLink, activeConversationId)) return;

    const { documentId } = pendingDocumentLink;
    // Cleared first: this effect re-runs on `conversations`, and the work
    // must happen exactly once.
    setPendingDocumentLink(null);

    void (async () => {
      const conversationId = activeConversationId;
      const conversation =
        conversations.find((item) => item.id === conversationId) ??
        queryClient.getQueryData<Conversation>(conversationKeys.detail(conversationId));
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
  }, [activeConversationId, api, conversations, linkDocumentToSpace, loadConversationLinkedDocuments, pendingDocumentLink, queryClient]);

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
    const knownRequested =
      conversations.find((conversation) => conversation.id === requestedConversationId) ??
      queryClient.getQueryData<Conversation>(conversationKeys.detail(requestedConversationId));
    if (knownRequested && isBoundChat(knownRequested)) {
      setSearchParams(
        (prev) => {
          if (prev.get('conversationId') !== requestedConversationId) return prev;
          const nextParams = new URLSearchParams(prev);
          nextParams.delete('conversationId');
          nextParams.delete('messageId');
          return nextParams;
        },
        { replace: true },
      );
      return;
    }
    if (activeConversationId === requestedConversationId) return;
    if (selectingConversationRef.current === requestedConversationId) return;

    selectingConversationRef.current = requestedConversationId;
    void selectConversation(requestedConversationId).finally(() => {
      const detail = queryClient.getQueryData<Conversation>(conversationKeys.detail(requestedConversationId));
      if (detail && isBoundChat(detail)) {
        setSearchParams(
          (prev) => {
            if (prev.get('conversationId') !== requestedConversationId) return prev;
            const nextParams = new URLSearchParams(prev);
            nextParams.delete('conversationId');
            nextParams.delete('messageId');
            return nextParams;
          },
          { replace: true },
        );
      } else if (detail?.tangentParentId) {
        const parentId = detail.tangentParentId;
        setSearchParams(
          (prev) => {
            if (prev.get('conversationId') !== requestedConversationId) return prev;
            const nextParams = new URLSearchParams(prev);
            nextParams.set('conversationId', parentId);
            return nextParams;
          },
          { replace: true },
        );
      }
      if (selectingConversationRef.current === requestedConversationId) {
        selectingConversationRef.current = null;
      }
    });
  }, [activeConversationId, conversations, queryClient, searchParams, selectConversation, setSearchParams]);

  useEffect(() => {
    const requestedConversationId = searchParams.get('conversationId');
    const requestedMessageId = searchParams.get('messageId');
    if (!requestedConversationId || requestedMessageId) return;
    if (activeConversationId !== requestedConversationId) return;

    setSearchParams(
      (prev) => {
        if (prev.get('conversationId') !== requestedConversationId || prev.get('messageId')) return prev;
        const nextParams = new URLSearchParams(prev);
        nextParams.delete('conversationId');
        return nextParams;
      },
      { replace: true },
    );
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
        setSearchParams(
          (prev) => {
            if (
              prev.get('conversationId') !== requestedConversationId ||
              prev.get('messageId') !== requestedMessageId
            ) {
              return prev;
            }
            const nextParams = new URLSearchParams(prev);
            nextParams.delete('conversationId');
            nextParams.delete('messageId');
            return nextParams;
          },
          { replace: true },
        );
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
        <ConversationSidebar onCollapse={() => setSidebarCollapsed(true)} createFlashcards={createFlashcards} />
      )}
      <ChatPanel showErrorBanner={sidebarCollapsed} showHeaderTitle />
      <ReaderPane rowWidth={row.width} availableWidth={row.available} resetKey={activeConversationId} />
      <ConversationSpotlight isOpen={isSpotlightOpen} onClose={() => setIsSpotlightOpen(false)} />
    </div>
  );
}
