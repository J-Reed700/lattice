import { memo, useContext, useEffect, useId, useMemo, useRef, useState } from 'react';

import { GitBranch, Paperclip } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { ContextualHint } from '@/components/Discoverability/ContextualHint';
import { TiptapViewer, textWithFormulas } from '@/components/TiptapEditor';
import { ClaimActionsPopover } from '@/features/chat/components/actions/ClaimActionsPopover';
import { ClaimHoverCard } from '@/features/chat/components/ClaimHoverCard';
import { EvidenceMargin } from '@/features/chat/components/EvidenceMargin';
import { MessageHeader } from '@/features/chat/components/message/MessageHeader';
import { useMessageActions } from '@/features/chat/components/message/useMessageActions';
import { useMessageMetadata } from '@/features/chat/components/message/useMessageMetadata';
import { useMessageVerification } from '@/features/chat/components/message/useMessageVerification';
import { UserPictures } from '@/features/chat/components/message/UserPictures';
import { VerificationDetails } from '@/features/chat/components/message/VerificationDetails';
import { MessageActions } from '@/features/chat/components/MessageActions';
import { MessageEditor } from '@/features/chat/components/MessageEditor';
import { TangentSelection, TangentSelectionContext } from '@/features/chat/components/tangents/TangentSelection';
import { TurnRecord } from '@/features/chat/components/turn/TurnRecord';
import { useMessageEvidence } from '@/features/chat/hooks/useMessageEvidence';
import { useRevealStreamingRef } from '@/features/chat/hooks/useRevealStreamingRef';
import { useChatFigures } from '@/features/chat/images/useChatFigures';
import { openInFolder, revealInFolder } from '@/features/chat/model/folderThreadHost';
import { isReviewHostingRoot, revealInReview, revealOnDiskInReview } from '@/features/chat/model/reviewThreadHost';
import { attachAnchoredOccurrences } from '@/features/reading/citations';
import { CitationHoverCard } from '@/features/reading/components/CitationHoverCard';
import { CitationSourcesRow } from '@/features/reading/components/CitationSourcesRow';
import { SourceCitations } from '@/features/reading/components/SourceCitations';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';
import { useDrawnReply } from '@/shared/conversations/useDrawnReply';
import { markHintSeen, useDiscoverabilityHint } from '@/shared/discoverability/hints';
import type { DisplayMessage, SourceWithMetadata } from '@/types/conversation';
import { withoutMarks } from '@/utils/replyPieces';

const lookupConversation = (s: ConversationsState, id: string | undefined) => (
  id ? (s.conversationsById?.get(id) ?? s.conversations.find((c) => c.id === id)) : undefined
);

const NO_SOURCES: SourceWithMetadata[] = [];

/** The answer as the reader sees it, each formula as its source. */
function readAnswer(answer: HTMLElement | null): string {
  if (!answer) return '';
  return withoutMarks(textWithFormulas(answer) ?? answer.innerText);
}

interface MessageProps {
  message: DisplayMessage;
  isFresh?: boolean;
  /** True when this is the newest message in the thread. */
  isLastTurn?: boolean;
  /** Id of the message immediately before this one, for "Send as branch". */
  previousMessageId?: string;
  /** Id of the message after this one: a question's answer, whose record names the model. */
  nextMessageId?: string;
  /** The model answering this chat's next turn can see pictures. */
  chatModelSeesImages?: boolean;
}

export const Message = memo(({
  message,
  isFresh = false,
  isLastTurn = false,
  previousMessageId,
  nextMessageId,
  chatModelSeesImages = false,
}: MessageProps) => {
  const navigate = useAppNavigate();
  const answerRef = useRef<HTMLDivElement>(null);
  const verificationPanelId = useId();
  const [isVerificationPanelExpanded, setIsVerificationPanelExpanded] = useState(false);

  const isUser = message.role === 'user';
  const isPending = message.status === 'pending';
  const isFailed = message.status === 'failed';
  const { errorMessage, isCancelled } = useMemo(() => {
    let parsedError: string | undefined;
    let cancelled = false;
    if ('metadata' in message && message.metadata) {
      try {
        const parsed: unknown = JSON.parse(message.metadata);
        if (parsed && typeof parsed === 'object') {
          if ('error' in parsed && typeof parsed.error === 'string') {
            const trimmed = parsed.error.trim();
            if (trimmed) parsedError = trimmed;
          }
          if ('cancelled' in parsed && parsed.cancelled === true) {
            cancelled = true;
          }
        }
      } catch {
        // Malformed historical metadata
      }
    }
    const directError = 'error' in message && typeof message.error === 'string' && message.error.trim()
      ? message.error.trim()
      : undefined;
    return {
      errorMessage: directError ?? (isFailed ? parsedError : undefined),
      isCancelled: cancelled,
    };
  }, [isFailed, message]);

  const messageId = 'id' in message ? message.id : undefined;
  const conversationId = 'conversationId' in message ? message.conversationId : undefined;

  const activeConversationId = useConversationsStore((s) => s.activeConversationId);
  const messageBookmark = useConversationsStore((s) =>
    messageId ? s.messageBookmarkMap.get(messageId) : undefined,
  );
  const verificationSummary = useConversationsStore((s) =>
    messageId ? s.messageVerification.get(messageId) : undefined,
  );
  const dismissFailedMessage = useConversationsStore((s) => s.dismissFailedMessage);
  const retryFailedMessage = useConversationsStore((s) => s.retryFailedMessage);
  const storedSources = useConversationsStore((s) =>
    messageId ? s.lastMessageSources.get(messageId) : undefined,
  );
  const persistedRetrieval = useConversationsStore((s) =>
    !isUser && !isPending && messageId ? s.messageRetrieval.get(messageId) ?? null : null,
  );
  const liveRetrievalForTurn = useConversationsStore((s) =>
    !isUser && isPending && conversationId ? s.liveRetrieval.get(conversationId) ?? null : null,
  );
  const liveStepsForTurn = useConversationsStore((s) =>
    isPending && conversationId ? s.liveSteps.get(conversationId) ?? null : null,
  );
  const liveModelForTurn = useConversationsStore((s) =>
    isPending && conversationId ? s.liveModel.get(conversationId) ?? null : null,
  );
  const turnRecord = useConversationsStore((s) =>
    messageId ? s.messageTurn.get(messageId) ?? null : null,
  );
  const answeredBy = useConversationsStore((s) =>
    isUser && nextMessageId ? s.messageTurn.get(nextMessageId)?.model?.name ?? null : null,
  );
  const isBusy = useConversationsStore((s) =>
    Boolean(conversationId && s.inFlightGenerations.has(conversationId)),
  );
  const selectConversation = useConversationsStore((s) => s.selectConversation);

  // One reader serves the whole thread. A message hands it a citation to show
  // and reads back where the viewer found it.
  const resolvedLocations = useReaderStore((s) => s.resolvedLocations);
  const showCitations = useCitationDisplayStore((s) => s.visible);

  const isMessageBookmarked = Boolean(messageBookmark);
  const canBookmarkMessage = Boolean(activeConversationId && messageId);
  const canDeleteMessage = Boolean(messageId);
  const domMessageId = messageId ? `message-${messageId}` : undefined;

  const rawSources: SourceWithMetadata[] = useMemo(() => {
    if ('sources' in message && message.sources && message.sources.length > 0) {
      return message.sources;
    }
    return storedSources ?? NO_SOURCES;
  }, [message, storedSources]);

  const sources: SourceWithMetadata[] = useMemo(
    () => attachAnchoredOccurrences(rawSources, message.reply),
    [rawSources, message.reply],
  );

  const isAssistantWithSources = !isUser && sources.length > 0;

  const { attachmentNames, pictures, picturesSeen, continuedFrom } = useMessageMetadata(message, isUser);

  const conversationTitle = useConversationsStore(
    (s) => lookupConversation(s, conversationId)?.title ?? null,
  );
  const conversationSpaceId = useConversationsStore(
    (s) => lookupConversation(s, conversationId)?.spaceId ?? null,
  );
  // An Explorer thread: its answers' line references open the folder's files.
  const explorerRoot = useConversationsStore(
    (s) => lookupConversation(s, conversationId)?.explorerRoot ?? null,
  );
  // A review's thread is bound to its repository's folder as well, so it shows
  // the same chips; they open in the review, which the folder's surface isn't showing.
  const reviewId = useConversationsStore(
    (s) => lookupConversation(s, conversationId)?.reviewId ?? null,
  );
  const showsCodeRefs = !isUser && Boolean(explorerRoot || reviewId);

  // In flight, the live event stream is the trace; once persisted, the message
  // metadata is. Never both, and never a stale one.
  const retrievalTrace = !isUser && isPending ? liveRetrievalForTurn : persistedRetrieval;

  /**
   * When this turn began, for the clocks on its running steps.
   *
   * A step records only its offset from the start of the turn, and the pending
   * bubble was created at that start — so its timestamp is the origin the
   * offsets are measured from. Reading it from the message rather than from
   * the moment a row is drawn is what lets a clock survive the record being
   * folded and opened again.
   */
  const turnStartedAt = useMemo(() => {
    if (isUser || !isPending) return null;
    const started = Date.parse(message.createdAt);
    return Number.isNaN(started) ? null : started;
  }, [isUser, isPending, message.createdAt]);

  const verification = useMessageVerification({ verificationSummary, isUser });
  const {
    claimsEvaluated,
    verificationPending,
    canExpandVerification,
    claimVerdicts,
    verificationBadge,
  } = verification;

  const tangents = useContext(TangentSelectionContext);
  const replyTangentHint = useDiscoverabilityHint('chat.replyTangent');
  const drawn = useDrawnReply(message, !isUser, showsCodeRefs);
  const normalizedMarkdownContent = drawn ? drawn.readable : message.content;
  // A review (including a code tangent opened inside it) keeps the reader's place: its columns do not move while an answer streams.
  useRevealStreamingRef(drawn?.files, showsCodeRefs && isPending && !reviewId && !isReviewHostingRoot(explorerRoot));

  const {
    isEditing,
    setIsEditing,
    isDeleteDialogOpen,
    modelChoice,
    handleCopy,
    handleBookmarkToggle,
    handleRegenerate,
    handleTryWithModel,
    handleBranch,
    handleEditSend,
    handleEditSendAsBranch,
    requestDeleteMessage,
    cancelDeleteMessage,
    confirmDeleteMessage,
  } = useMessageActions({
    message,
    messageId,
    conversationId,
    conversationSpaceId,
    previousMessageId,
    activeConversationId,
    isMessageBookmarked,
    normalizedMarkdownContent,
  });

  const {
    citationMap, citationNumbers, openCitation, openSource, provenanceBySource,
    articleRef, citationHover, claimHover, claimActions, setClaimActions,
    handleBodyClick, handleBodyKeyDown, handleBodyMouseOver, handleBodyMouseLeave,
    hoveredSource, hoveredVerdict, activeEvidence, hasEvidenceMargin, setLit,
  } = useMessageEvidence({
    sources, ownerKey: messageId ?? domMessageId ?? '', conversationId: conversationId ?? activeConversationId ?? null,
    isAssistantWithSources,
    showCitations, claimVerdicts, showsCodeRefs,
    revealInExplorer: (path, range) => {
      if (reviewId || isReviewHostingRoot(explorerRoot)) {
        revealOnDiskInReview(path, { first: range.startLine, last: range.endLine });
      } else {
        revealInFolder(path, range);
      }
    },
    openInExplorer: (path) => {
      if (reviewId || isReviewHostingRoot(explorerRoot)) {
        revealOnDiskInReview(path, null);
      } else {
        openInFolder(path);
      }
    },
    revealRevision: (target, lines) => {
      if (reviewId || isReviewHostingRoot(explorerRoot)) {
        revealInReview(target, lines);
      } else if (lines) {
        revealInFolder(target.path, { startLine: lines.first, endLine: lines.last });
      } else {
        openInFolder(target.path);
      }
    },
  });
  const figures = useChatFigures(message, citationMap);
  useEffect(() => {
    if (!showCitations) setIsVerificationPanelExpanded(false);
  }, [showCitations]);

  const citationFootnotes = useMemo(() => {
    if (!showCitations || !isAssistantWithSources || citationMap.size === 0) return null;
    const entries = Array.from(citationMap.entries()).sort(([a], [b]) => a - b);
    return (
      <CitationSourcesRow
        className="mt-3"
        entries={entries.map(([num, source], position) => ({
          number: num,
          source,
          provenanceLabel: provenanceBySource.get(source.chunkId),
          resolvedLocation: resolvedLocations.get(source.chunkId),
          onView: () => openCitation(position),
        }))}
      />
    );
  }, [showCitations, isAssistantWithSources, citationMap, provenanceBySource, resolvedLocations, openCitation]);

  const timestamp = new Date(message.createdAt).toLocaleTimeString([], {
    hour: '2-digit',
    minute: '2-digit',
  });

  const tangentSource = !isUser && !isPending && !isFailed && message.status !== 'processing' && conversationId && messageId
    ? {
        conversationId,
        messageId,
        getText: () => {
          const text = readAnswer(answerRef.current) || normalizedMarkdownContent;
          if (text.trim()) markHintSeen('chat.replyTangent');
          return text;
        },
      }
    : undefined;

  return (
    <>
      <article
        ref={articleRef}
        id={domMessageId}
        data-role={message.role}
        className={`chat-turn group ${isUser ? 'pb-2 pt-7' : 'pb-5 pt-3'}${isFresh ? ' animate-in fade-in-0 slide-in-from-bottom-1 duration-base ease-out' : ''}`}
      >
        <div className="chat-turn-grid">
        <div className="chat-turn-main min-w-0 px-3.5 @md:px-6">
        <MessageHeader
          message={message}
          isUser={isUser}
          isPending={isPending}
          isFailed={isFailed}
          isCancelled={isCancelled}
          errorMessage={errorMessage}
          isLastTurn={isLastTurn}
          isBusy={isBusy}
          conversationId={conversationId}
          continuedFrom={continuedFrom}
          selectConversation={selectConversation}
          retryFailedMessage={retryFailedMessage}
          dismissFailedMessage={dismissFailedMessage}
          handleRegenerate={handleRegenerate}
          showCitations={showCitations}
          verificationSummary={verificationSummary}
          verificationPending={verificationPending}
          verificationBadge={verificationBadge}
          canExpandVerification={canExpandVerification}
          isVerificationPanelExpanded={isVerificationPanelExpanded}
          setIsVerificationPanelExpanded={setIsVerificationPanelExpanded}
          verificationPanelId={verificationPanelId}
          isMessageBookmarked={isMessageBookmarked}
          timestamp={timestamp}
        />

        {/* Verification details panel */}
        {showCitations && !isUser && verificationSummary && verificationSummary.enabled && claimsEvaluated > 0 && isVerificationPanelExpanded && (
          <VerificationDetails verificationPanelId={verificationPanelId} verification={verification} />
        )}

        <TurnRecord
          trace={retrievalTrace}
          record={turnRecord}
          liveSteps={liveStepsForTurn}
          liveModel={liveModelForTurn}
          turnStartedAt={turnStartedAt}
          isPending={!isUser && isPending}
          isWriting={message.content.trim().length > 0}
          verification={verificationSummary ?? null}
          conversationId={conversationId ?? activeConversationId ?? null}
        />

        {/* Body prose — tiptap.css styles inherit `font-family` from this wrapper. */}
        {isUser && isEditing ? (
          <MessageEditor
            initialValue={message.content}
            isBusy={isBusy}
            onCancel={() => setIsEditing(false)}
            onSend={handleEditSend}
            onSendAsBranch={handleEditSendAsBranch}
          />
        ) : (
        <div
          ref={answerRef}
          onClick={isUser ? undefined : handleBodyClick}
          onKeyDown={isUser ? undefined : handleBodyKeyDown}
          onMouseOver={isUser || !showCitations ? undefined : handleBodyMouseOver}
          onMouseLeave={isUser || !showCitations ? undefined : handleBodyMouseLeave}
          className={`wrap-break-word wrap-anywhere ${
            isUser
              ? 'ml-auto w-fit max-w-[85%] rounded-2xl rounded-br-sm border border-border-subtle bg-surface px-4 py-2.5 font-sans text-md leading-[1.55] text-text-primary shadow-sm'
              : 'chat-answer max-w-none font-serif text-base leading-[1.7]'
          }`}
        >
          <TangentSelection conversationId={conversationId} messageId={messageId} enabled={!isUser && !isPending && !isFailed && message.status !== 'processing'}>
          <TiptapViewer
            content={drawn ? drawn.markdown : message.content}
            citationNumbers={citationNumbers}
            marks={drawn?.numbers}
            claims={isUser ? undefined : claimVerdicts}
            claimsActivatable
            showEvidence={showCitations}
            codeRefs={showsCodeRefs}
            files={drawn?.files}
            streaming={isPending}
            images={figures}
          />
          </TangentSelection>
          {/* Streaming cursor — spec §3.7 */}
          {!isUser && isPending && (
            <span
              aria-hidden="true"
              className="inline-block text-[hsl(var(--text-tertiary))] align-baseline"
              style={{ width: '0.5em', animation: 'chat-cursor-blink 1s steps(2, end) infinite' }}
            >
              ▍
            </span>
          )}
        </div>
        )}

        {/* The pictures this message carried. */}
        {isUser && pictures.length > 0 && (
          <UserPictures
            pictures={pictures}
            picturesSeen={picturesSeen}
            answeredBy={answeredBy}
            restageIn={messageId && conversationId && chatModelSeesImages ? conversationId : null}
          />
        )}

        {/* The files this message brought into the conversation. */}
        {isUser && attachmentNames.length > 0 && (
          <div className="mt-1.5 ml-auto flex w-fit max-w-[85%] flex-wrap justify-end gap-1.5">
            {attachmentNames.map((name) => (
              <span
                key={name}
                className="inline-flex items-center gap-1 rounded-full border border-border-subtle bg-surface px-2.5 py-0.5 text-xxs text-text-secondary shadow-sm"
              >
                <Paperclip className="h-3 w-3" strokeWidth={1.6} />
                {name}
              </span>
            ))}
          </div>
        )}

        {/* The narrow form of the evidence; the margin replaces it where there is room. */}
        <div className="evidence-inline">
        {citationFootnotes}

        {/* Source citations (assistant-only) */}
        {showCitations && isAssistantWithSources && (
          <SourceCitations
            sources={sources}
            provenanceBySource={provenanceBySource}
            resolvedLocations={resolvedLocations}
            onViewSource={openSource}
          />
        )}
        </div>

        {/* Inline actions */}
        <MessageActions
          role={message.role}
          isLastTurn={isLastTurn}
          canBookmark={canBookmarkMessage}
          canDelete={canDeleteMessage}
          canBranch={Boolean(conversationId && messageId)}
          isBookmarked={isMessageBookmarked}
          isBusy={isBusy}
          modelChoice={modelChoice}
          onCopy={handleCopy}
          onBookmarkToggle={handleBookmarkToggle}
          onDelete={requestDeleteMessage}
          onRegenerate={handleRegenerate}
          onTryWithModel={handleTryWithModel}
          onEdit={() => setIsEditing(true)}
          onBranch={handleBranch}
          tangentSource={tangentSource}
          answerSources={isAssistantWithSources ? sources : undefined}
          answerMarkdown={isUser ? undefined : normalizedMarkdownContent}
          answerVerification={verificationSummary ?? null}
          conversationTitle={conversationTitle}
          answerTurn={turnRecord ?? undefined}
          listen={!isUser && messageId && !isPending && !isFailed && message.status !== 'processing' && normalizedMarkdownContent.trim()
            ? { sourceId: `message:${messageId}`, markdown: normalizedMarkdownContent }
            : undefined}
        />
        {isLastTurn && tangentSource && tangents && replyTangentHint.visible && (
          <ContextualHint
            onDismiss={replyTangentHint.dismiss}
            icon={GitBranch}
            className="mt-1.5"
          >
            Tip: highlight any text in a reply to branch a side Tangent without breaking this thread.
          </ContextualHint>
        )}
        </div>
        {showCitations && isAssistantWithSources && (
          <EvidenceMargin
            citationMap={citationMap}
            activeNumbers={activeEvidence}
            activeOccurrence={citationHover ? { number: citationHover.number, occurrence: citationHover.occurrence } : null}
            claimVerdicts={claimVerdicts}
            provenanceBySource={provenanceBySource}
            resolvedLocations={resolvedLocations}
            onOpen={(number) => {
              const source = citationMap.get(number);
              if (source) openSource(source);
            }}
            onHoverNumber={(number) => setLit(number === null ? null : `[data-cite="${number}"]`)}
            onCompareDocuments={(ids) =>
              navigate(`/compare?${new URLSearchParams({ ids: ids.join(',') }).toString()}`)
            }
          />
        )}
        </div>
      </article>

      {/* Beside a margin the passage is already on screen; a card would repeat it. */}
      <CitationHoverCard
        hover={showCitations && citationHover && !hasEvidenceMargin() ? citationHover : null}
        source={hoveredSource}
        location={hoveredSource ? resolvedLocations.get(hoveredSource.chunkId) ?? null : null}
        provenanceLabel={hoveredSource ? provenanceBySource.get(hoveredSource.chunkId) : undefined}
      />
      <ClaimHoverCard hover={showCitations ? claimHover : null} verdict={hoveredVerdict} citationMap={citationMap} />
      {showCitations && claimActions && claimVerdicts[claimActions.index] && (
        <ClaimActionsPopover
          anchor={claimActions.rect}
          verdict={claimVerdicts[claimActions.index]!}
          citationMap={citationMap}
          conversationId={conversationId ?? null}
          maxRight={claimActions.maxRight}
          onClose={() => setClaimActions(null)}
        />
      )}
      <ConfirmDialog
        isOpen={isDeleteDialogOpen}
        variant="danger"
        title="Delete message?"
        message="Delete this message? This can’t be undone."
        confirmLabel="Delete"
        confirmDisabled={isBusy}
        onConfirm={confirmDeleteMessage}
        onCancel={cancelDeleteMessage}
      />
    </>
  );
});
