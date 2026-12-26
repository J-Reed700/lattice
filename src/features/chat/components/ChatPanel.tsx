import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { motion, useReducedMotion } from 'framer-motion';
import { AlertCircle, X } from 'lucide-react';

import { ChatEmptyStateIngestDelta } from '@/features/chat/components/ChatEmptyStateIngestDelta';
import { chatPaletteCommands } from '@/features/chat/components/chatPaletteCommands';
import { ChatStarters } from '@/features/chat/components/ChatStarters';
import { CompactionStatus } from '@/features/chat/components/CompactionStatus';
import { Composer } from '@/features/chat/components/composer/Composer';
import { ConversationLinkedDocumentsPanel } from '@/features/chat/components/ConversationLinkedDocumentsPanel';
import { ConversationMemoryPanel } from '@/features/chat/components/ConversationMemoryPanel';
import { ConversationNavigator } from '@/features/chat/components/ConversationNavigator';
import { ImportFailuresNotice } from '@/features/chat/components/ImportFailuresNotice';
import { Message } from '@/features/chat/components/Message';
import { NoConversationOpen } from '@/features/chat/components/NoConversationOpen';
import { StarterList } from '@/features/chat/components/StarterList';
import { ConversationTangents } from '@/features/chat/components/tangents/ConversationTangents';
import { UtilityModelNotice } from '@/features/chat/components/UtilityModelNotice';
import { VirtualizedMessageList } from '@/features/chat/components/VirtualizedMessageList';
import { useAttachmentImport } from '@/features/chat/hooks/useAttachmentImport';
import { useChatCompaction } from '@/features/chat/hooks/useChatCompaction';
import { useChatSwitchActions } from '@/features/chat/hooks/useChatSwitchActions';
import { useComposer } from '@/features/chat/hooks/useComposer';
import { useThreadMessages } from '@/features/chat/hooks/useThreadMessages';
import { useThreadScroll } from '@/features/chat/hooks/useThreadScroll';
import { useActiveModels } from '@/features/model/hooks/useActiveModels';
import { useCloudModelCatalogs } from '@/features/model/hooks/useCloudModels';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import { degradedReasonFor, useLoadedModels } from '@/features/model/hooks/useLoadedModels';
import { selectIsChatWarming, useModelWarmupStore } from '@/features/model/stores/modelWarmupStore';
import { useOpenSpaces } from '@/features/spaces/components/SpacePickerPopover';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';
import type { ChatModelChoice } from '@/lib/bindings';
import type { PaletteCommand } from '@/shared/commands/paletteCommandsStore';
import { useRegisterPaletteCommands } from '@/shared/commands/useRegisterPaletteCommands';
import { isBoundChat } from '@/shared/conversations/boundChats';
import { useConversationsStore, useThreadStartsAfter } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';
import { useSettingsQuery } from '@/shared/settings/useSettingsQuery';
import { toast } from '@/stores/toastStore';
import type { OptimisticMessage } from '@/types/conversation';
import {
  buildChatModelOptions,
  isUnavailableChatModel,
  resolveDefaultChatOption,
  resolveEffectiveChatOption,
  sameModelRef,
} from '@/utils/chatModelSelection';
import { createDefaultConversationTitle } from '@/utils/conversationTitles';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

export interface ChatPanelProps {
  /** A line above the composer from the surface hosting this chat. */
  composerNotice?: ReactNode;
  /** Chips at the top of the composer for what the host sends with the next turn. */
  composerChips?: ReactNode;
  /** What an empty thread suggests, in place of the library's questions. */
  starters?: string[];
  /** A line an empty thread opens with, above the starters or alone when there are none. It too replaces the library's questions. */
  startersNote?: string;
  /** A chat inside another panel, a tangent: no tangents, palette verbs or app-wide notices of its own. */
  embedded?: boolean;
  /** Focus the composer when the chat opens. */
  autoFocus?: boolean;
  /** Render the store error banner inside this panel (e.g. when the sidebar is collapsed or absent). */
  showErrorBanner?: boolean;
  /** Show the active conversation's editable title in the chat's top bar (for surfaces without their own chat header). */
  showHeaderTitle?: boolean;
}

const DEFAULT_CHOICE: ChatModelChoice = { kind: 'default' };
const NO_COMMANDS: PaletteCommand[] = [];
const EMPTY_OPTIMISTIC: readonly OptimisticMessage[] = [];

export function ChatPanel({
  composerNotice,
  composerChips,
  starters,
  startersNote,
  embedded = false,
  autoFocus = false,
  showErrorBanner,
  showHeaderTitle = false,
}: ChatPanelProps = {}) {
  const { downloadedModels } = useDownloadedModels();
  const { activeModels } = useActiveModels();
  const { catalogs } = useCloudModelCatalogs();
  const loadedModels = useLoadedModels();
  const activeConversationId = useConversationsStore((state) => state.activeConversationId);
  const conversations = useConversationsStore((state) => state.conversations);
  const conversationsById = useConversationsStore((state) => state.conversationsById);
  const spaces = useConversationsStore((state) => state.spaces);
  const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const isSending = useConversationsStore((state) =>
    Boolean(state.activeConversationId && state.inFlightGenerations.has(state.activeConversationId)),
  );
  const scopedOptimisticRef = useRef<readonly OptimisticMessage[]>(EMPTY_OPTIMISTIC);
  const selectScopedOptimistic = useCallback(
    (state: ConversationsState): readonly OptimisticMessage[] => {
      const targetId = state.activeConversationId;
      const prev = scopedOptimisticRef.current;
      if (!targetId || !state.optimisticMessages) {
        if (prev.length === 0) return prev;
        scopedOptimisticRef.current = EMPTY_OPTIMISTIC;
        return EMPTY_OPTIMISTIC;
      }
      const next: OptimisticMessage[] = [];
      for (const message of state.optimisticMessages.values()) {
        if (message.conversationId === targetId || message.conversationId === 'temp') {
          next.push(message);
        }
      }
      if (next.length === 0) {
        if (prev.length === 0) return prev;
        scopedOptimisticRef.current = EMPTY_OPTIMISTIC;
        return EMPTY_OPTIMISTIC;
      }
      if (next.length === prev.length && next.every((item, index) => item === prev[index])) {
        return prev;
      }
      scopedOptimisticRef.current = next;
      return next;
    },
    [],
  );
  const optimisticMessages = useConversationsStore(selectScopedOptimistic);
  const pinnedModel = useConversationsStore((state) =>
    state.activeConversationId && state.inFlightGenerations.has(state.activeConversationId)
      ? state.liveModel?.get(state.activeConversationId)
      : undefined,
  );
  const messageRetrieval = useConversationsStore((state) => state.messageRetrieval);
  const cancelGeneration = useConversationsStore((state) => state.cancelGeneration);
  const error = useConversationsStore((state) => state.error);
  const clearError = useConversationsStore((state) => state.clearError);
  const createConversation = useConversationsStore((state) => state.createConversation);
  const regenerateResponse = useConversationsStore((state) => state.regenerateResponse);
  const forkConversation = useConversationsStore((state) => state.forkConversation);
  const selectConversation = useConversationsStore((state) => state.selectConversation);
  const settings = useSettingsQuery().data;
  const threadStartsAfter = useThreadStartsAfter();

  const [isCreatingConversation, setIsCreatingConversation] = useState(false);
  // The memory reader is an overlay off the palette, like the source reader:
  // a read-only look at what was recorded, never a place to edit it.
  const [isMemoryOpen, setIsMemoryOpen] = useState(false);
  const panelRef = useRef<HTMLDivElement>(null);
  const modelLabelRef = useRef<HTMLButtonElement>(null);
  const prefersReducedMotion = useReducedMotion();

  const { messages, messageContentById, getMessageKey, getPersistedMessageId } = useThreadMessages(
    activeConversationId,
    conversations,
    optimisticMessages
  );
  const {
    scrollContainerRef,
    messageListRef,
    shouldAutoScrollRef,
    visibleMessage,
    handleVisibleMessage,
    navigateToMessage,
    navigateToLatest,
    freshMessageKeys,
  } = useThreadScroll({ activeConversationId, messages, getMessageKey, prefersReducedMotion });

  const {
    compactionRun,
    dismissCompaction,
    handleCancelCompaction,
    isCompacting,
    compactionRecord,
    handleCompact,
  } = useChatCompaction({
    activeConversationId,
    conversations,
    scrollContainerRef,
    shouldAutoScrollRef,
  });

  const handleCancel = async () => {
    if (!activeConversationId || !isSending) return;
    await cancelGeneration(activeConversationId);
  };

  const activeConversation = useMemo(
    () => (activeConversationId
      ? (conversationsById?.get(activeConversationId)
        ?? conversations.find((conversation) => conversation.id === activeConversationId)
        ?? null)
      : null),
    [conversations, conversationsById, activeConversationId]
  );
  const conversationSpaceId = activeConversation?.spaceId ?? null;
  const isScopedToLinkedFiles = Boolean(
    conversationSpaceId && conversationSpaceId !== GENERAL_SPACE_ID
  );
  /**
   * Which space the empty state's suggested questions come from. The chat being
   * shown decides; before one exists, the sidebar's selection is the next best
   * answer, because that is the space the first message will land in.
   */
  const startersSpaceId = conversationSpaceId ?? selectedSpaceId ?? null;

  const attachments = useAttachmentImport({
    dropTargetRef: panelRef,
    conversationId: activeConversationId ?? null,
    scopedSpaceId: isScopedToLinkedFiles ? conversationSpaceId : null,
  });

  const openSpaces = useOpenSpaces();
  const conversationSpaceName =
    spaces.find((space) => space.id === conversationSpaceId)?.name ?? null;
  // With General alone there is nothing to choose and nothing to explain.
  const showSpacePicker = Boolean(
    activeConversationId && conversationSpaceName && (openSpaces.length > 1 || isScopedToLinkedFiles)
  );

  // This chat's model: its own choice, or the Settings default it follows.
  const llmSettings = settings?.llm;
  const modelChoice = activeConversation?.modelChoice ?? DEFAULT_CHOICE;
  const onDefaultModel = modelChoice.kind === 'default';
  const effectiveModel = useMemo(
    () => resolveEffectiveChatOption(modelChoice, llmSettings, downloadedModels, catalogs, activeModels),
    [modelChoice, llmSettings, downloadedModels, catalogs, activeModels]
  );
  const defaultModelOption = useMemo(
    () => resolveDefaultChatOption(llmSettings, downloadedModels, catalogs, activeModels),
    [llmSettings, downloadedModels, catalogs, activeModels]
  );
  const chatModelOptions = useMemo(
    () => buildChatModelOptions(llmSettings, downloadedModels, catalogs, activeModels),
    [llmSettings, downloadedModels, catalogs, activeModels]
  );
  const effectiveRef = effectiveModel && !isUnavailableChatModel(effectiveModel) ? effectiveModel.ref : null;
  // While a turn runs, the model it is pinned to says whether it fell back to
  // the CPU; otherwise the loaded models do. A choice changed mid-turn is not
  // the pinned model, so only a match counts.
  const degradedReason = pinnedModel && sameModelRef(pinnedModel.model, effectiveRef)
    ? pinnedModel.degraded ?? null
    : degradedReasonFor(effectiveRef, loadedModels);
  const activeModelLabel = effectiveModel?.label ?? null;
  const hasChatModel = effectiveModel !== null;
  // Showing a picture again only helps a model that can see it.
  const chatModelSeesImages = Boolean(
    effectiveModel && !isUnavailableChatModel(effectiveModel) && effectiveModel.seesImages === true,
  );

  // Mask the input while the default model warms up, and while there is no
  // model to answer with. Warm-up is the default model's: a chat on a model
  // of its own neither waits for it nor fails with it.
  const isDefaultWarming = useModelWarmupStore(selectIsChatWarming);
  const defaultWarmupPhase = useModelWarmupStore((state) => state.chat.phase);
  const isChatWarming = onDefaultModel && isDefaultWarming;
  const chatWarmupPhase = onDefaultModel ? defaultWarmupPhase : 'idle';
  const isChatUnavailable = isChatWarming || !hasChatModel;

  // Report the completed turn. Initial retrieval can fail and a later tool
  // search can recover while generation is still running.
  const retrievalUnavailableReason = useMemo(() => {
    if (!activeConversationId || isSending) return null;
    const conversationMessages =
      conversations.find((conversation) => conversation.id === activeConversationId)?.messages ?? [];
    for (let index = conversationMessages.length - 1; index >= 0; index -= 1) {
      const candidate = conversationMessages[index];
      if (candidate.role !== 'assistant') continue;
      const trace = messageRetrieval.get(candidate.id);
      if (trace && (trace.files > 0 || trace.passages > 0)) return null;
      return trace?.unavailableReason ?? null;
    }
    return null;
  }, [activeConversationId, conversations, isSending, messageRetrieval]);

  const composer = useComposer({
    conversationId: activeConversationId ?? null,
    conversationSpaceId,
    conversationSpaceName,
    isSending,
    isCompacting,
    isChatUnavailable,
    canCompact: Boolean(activeConversationId) && !isCompacting && messages.length > 0,
    onCompact: (conversationId) => void handleCompact(conversationId),
    attachments,
  });
  const { applyFocusDocuments, resolveEffectiveToolPreferences } = composer;
  const { chooseFiles } = attachments;
  useEffect(() => {
    if (autoFocus) composer.textareaRef.current?.focus();
  }, [autoFocus, composer.textareaRef]);
  const { handleChangeSpace, handleSearchGeneral, handleChooseChatModel, handleUseDefault } = useChatSwitchActions({
    activeConversationId,
    applyFocusDocuments,
  });

  const handleCreateEmptyStateConversation = async () => {
    if (isCreatingConversation) return;
    setIsCreatingConversation(true);
    try {
      await createConversation(createDefaultConversationTitle());
    } catch (error) {
      // The controller's message names the actual fix (an unavailable space,
      // a database error); swallowing it left a dead button. A missing model
      // no longer stops a chat being made: its first turn says so.
      toast.error("Couldn't start a conversation", {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsCreatingConversation(false);
    }
  };

  const lastMessage = messages.length > 0 ? messages[messages.length - 1] : null;
  const canRegenerate = Boolean(
    activeConversationId && !isSending && lastMessage?.role === 'assistant'
  );
  const paletteCommands = useMemo(
    () =>
      chatPaletteCommands({
        activeConversationId,
        activeModelLabel,
        canRegenerate,
        canSwitchModel: chatModelOptions.length > 0,
        downloadedModels,
        forkConversation,
        chooseFiles,
        handleCompact,
        handleSearchGeneral,
        conversationSpaceName,
        isCompacting,
        isScopedToLinkedFiles,
        messageCount: messages.length,
        regenerateResponse,
        resolveEffectiveToolPreferences,
        setIsMemoryOpen,
        modelLabelRef,
      }),
    [
      activeConversationId,
      activeModelLabel,
      canRegenerate,
      chatModelOptions.length,
      downloadedModels,
      forkConversation,
      chooseFiles,
      handleCompact,
      handleSearchGeneral,
      conversationSpaceName,
      isCompacting,
      isScopedToLinkedFiles,
      messages.length,
      regenerateResponse,
      resolveEffectiveToolPreferences,
    ]
  );
  useRegisterPaletteCommands(embedded ? NO_COMMANDS : paletteCommands);

  const shouldShowErrorBanner = (showErrorBanner ?? !embedded) && Boolean(error);
  const errorBanner = shouldShowErrorBanner && error ? (
    <div
      role="alert"
      className="mx-3.5 mt-3 flex shrink-0 items-center justify-between gap-3 rounded-lg border border-danger-muted bg-danger-muted px-3 py-2 @md:mx-6"
    >
      <div className="flex min-w-0 items-center gap-2">
        <AlertCircle className="h-4 w-4 shrink-0 text-danger-fg" />
        <p className="break-words text-xs text-danger-fg">{error}</p>
      </div>
      <button
        type="button"
        onClick={() => clearError?.()}
        className="shrink-0 text-danger-fg opacity-70 transition-opacity hover:opacity-100"
        aria-label="Dismiss error"
        title="Dismiss"
      >
        <X className="h-3 w-3" />
      </button>
    </div>
  ) : null;

  const renderMessageItem = useCallback((message: typeof messages[number], index: number) => {
    const key = getMessageKey(message);
    const previous = index > 0 ? messages[index - 1] : null;
    const next = index < messages.length - 1 ? messages[index + 1] : null;
    const showCompactionDivider =
      Boolean(compactionRecord) &&
      'id' in message &&
      message.id === compactionRecord?.upToMessageId;
    return (
      <>
        <Message
          message={message}
          isFresh={!prefersReducedMotion && freshMessageKeys.has(key)}
          isLastTurn={index === messages.length - 1}
          previousMessageId={
            previous ? ('id' in previous ? previous.id : undefined) : threadStartsAfter
          }
          nextMessageId={next && 'id' in next ? next.id : undefined}
          chatModelSeesImages={chatModelSeesImages}
        />
        {showCompactionDivider && compactionRecord && (
          <div
            className="chat-column mx-auto flex w-full items-center gap-3 px-3.5 py-2 @md:px-6"
            role="separator"
            aria-label="Context compacted"
          >
            <div className="h-px flex-1 bg-[hsl(var(--border-default))]" />
            <span className="text-xxs uppercase tracking-wide text-[hsl(var(--text-muted))]">
              Context compacted
            </span>
            <div className="h-px flex-1 bg-[hsl(var(--border-default))]" />
          </div>
        )}
      </>
    );
  }, [
    chatModelSeesImages,
    compactionRecord,
    freshMessageKeys,
    getMessageKey,
    messages,
    prefersReducedMotion,
    threadStartsAfter,
  ]);

  if (!activeConversationId) {
    return (
      <div className="flex h-full min-h-0 min-w-0 flex-1 flex-col bg-bg">
        {errorBanner}
        <NoConversationOpen
          hasConversations={conversations.some((conversation) => !isBoundChat(conversation))}
          isCreatingConversation={isCreatingConversation}
          onCreate={handleCreateEmptyStateConversation}
        />
      </div>
    );
  }

  const boundEmptyNote =
    !starters && !startersNote && activeConversation && isBoundChat(activeConversation)
      ? activeConversation.reviewId
        ? 'Ask about these changes, or select lines to focus.'
        : activeConversation.explorerRoot
          ? 'Ask about this folder, or select lines in a file.'
          : 'Ask a question to start.'
      : undefined;
  const effectiveStartersNote = startersNote ?? boundEmptyNote;

  const panel = (
    <div
      ref={panelRef}
      data-thread={messages.length > 0 || undefined}
      className="chat-panel relative flex h-full min-h-0 min-w-0 flex-1 flex-col bg-bg"
    >
      {attachments.isDragging && (
        <div className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center border-2 border-dashed border-[hsl(var(--accent))] bg-bg/80 transition-opacity duration-fast">
          <p className="text-sm text-[hsl(var(--text-secondary))]">
            Drop files to add them to this conversation.
          </p>
        </div>
      )}
      {!embedded && (
        <>
          <ImportFailuresNotice />
          <UtilityModelNotice />
        </>
      )}
      {errorBanner}
      <ConversationMemoryPanel
        conversationId={activeConversationId}
        isOpen={isMemoryOpen}
        onClose={() => setIsMemoryOpen(false)}
        messageContentById={messageContentById}
        onOpenConversation={(id) => { setIsMemoryOpen(false); void selectConversation(id); }}
      />
      {/* Thread scroll region */}
      <div className="relative flex min-h-0 flex-1">
      <div
        ref={scrollContainerRef}
        className={`min-h-0 min-w-0 flex-1 overflow-y-auto ${messages.length >= 2 ? '@md:px-8' : ''}`}
        onScroll={(event) => {
          const container = event.currentTarget;
          const distanceFromBottom =
            container.scrollHeight - container.scrollTop - container.clientHeight;
          shouldAutoScrollRef.current = distanceFromBottom <= 96;
        }}
      >
        <div className="chat-column chat-thread-column mx-auto w-full">
          {messages.length === 0 ? (
            <div className="flex min-h-[50vh] flex-col items-center justify-center px-3.5 @md:px-6">
              <div className="w-full max-w-[520px]">
                {starters || effectiveStartersNote ? (
                  <StarterList starters={starters ?? []} note={effectiveStartersNote} onPick={composer.fill} />
                ) : (
                  <>
                    <ChatStarters
                      spaceId={startersSpaceId}
                      onPick={composer.fill}
                    />
                    <ChatEmptyStateIngestDelta />
                  </>
                )}
              </div>
            </div>
          ) : (
            <motion.div
              key={activeConversationId ?? 'empty'}
              initial={prefersReducedMotion ? false : { opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            >
              <VirtualizedMessageList
                ref={messageListRef}
                items={messages}
                scrollElementRef={scrollContainerRef}
                getKey={getMessageKey}
                getMessageId={getPersistedMessageId}
                onVisibleIndexChange={handleVisibleMessage}
                renderItem={renderMessageItem}
              />
            </motion.div>
          )}

          {/* Where a /compact stands: running, then what it did or why not. */}
          {compactionRun && activeConversationId && (
            <CompactionStatus
              key={`${activeConversationId}-${compactionRun.startedAt}`}
              run={compactionRun}
              onCancel={() => void handleCancelCompaction(activeConversationId)}
              onDismiss={() => dismissCompaction(activeConversationId)}
            />
          )}

          {/* Sticky sources-in-this-conversation footer, above the composer */}
          <div className="chat-column mx-auto w-full px-3.5 @md:px-6">
            <ConversationLinkedDocumentsPanel
              conversationId={activeConversationId}
              scopedSpaceName={isScopedToLinkedFiles ? conversationSpaceName : null}
              onMoveToGeneral={() => void handleSearchGeneral()}
            />
          </div>
        </div>
      </div>

        <ConversationNavigator
          key={activeConversationId}
          messages={messages}
          activeIndex={visibleMessage.conversationId === activeConversationId ? visibleMessage.index : messages.length - 1}
          getKey={getMessageKey}
          onNavigate={navigateToMessage}
          onLatest={navigateToLatest}
        />
      </div>

      <Composer
        composer={composer}
        attachments={attachments}
        modelNotice={{
          hasChatModel,
          warmupPhase: chatWarmupPhase,
          retrievalUnavailableReason,
          unavailableModel: isUnavailableChatModel(effectiveModel)
            ? { reason: effectiveModel.reason, onUseDefault: () => void handleUseDefault() }
            : null,
        }}
        notice={composerNotice}
        chips={composerChips}
        space={showSpacePicker ? { id: conversationSpaceId, name: conversationSpaceName, onChange: handleAsyncEvent(handleChangeSpace) } : null}
        model={{
          choice: modelChoice,
          effective: effectiveModel,
          defaultOption: defaultModelOption,
          degraded: degradedReason,
          canChoose: chatModelOptions.length > 0,
          onSelect: handleChooseChatModel,
          onUseDefault: handleUseDefault,
          triggerRef: modelLabelRef,
        }}
        isSending={isSending}
        isCompacting={isCompacting}
        isChatUnavailable={isChatUnavailable}
        onCancel={() => void handleCancel()}
      />
    </div>
  );

  if (embedded) return panel;
  return (
    <ConversationTangents
      key={activeConversationId}
      conversationId={activeConversationId}
      conversationTitle={showHeaderTitle ? activeConversation?.title : undefined}
      chat={ChatPanel}
    >
      {panel}
    </ConversationTangents>
  );
}
