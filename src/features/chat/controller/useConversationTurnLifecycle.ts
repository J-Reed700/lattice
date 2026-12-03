import { useCallback } from 'react';

import { listen } from '@tauri-apps/api/event';

import { useApi } from '@/contexts/ApiContext';
import { folderFocusFor } from '@/features/chat/model/folderThreadHost';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { migrateStagedFiles } from '@/features/chat/stores/stagedFilesStore';
import { LOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useLoadedModels';
import type { ChatResponse, ChatStreamEventDto } from '@/lib/bindings';
import { isBoundChat } from '@/shared/conversations/boundChats';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { GenerationOutcome, RegenerateOptions } from '@/shared/conversations/conversationsStore.types';
import { parseSources } from '@/shared/conversations/sourceMetadata';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import type { ApiResult } from '@/types';
import { ErrorCode } from '@/types/api/errorCodes';
import type {
  ChatImage, Conversation, ConversationMessage, OptimisticMessage, SourceWithMetadata, ToolPreferences,
} from '@/types/conversation';
import { RetrievalTraceSchema, TurnModelSchema, TurnStepSchema } from '@/types/conversation';
import { ChatStreamStatus } from '@/types/events';
import { createDefaultConversationTitle } from '@/utils/conversationTitles';
import { createFrameBatcher } from '@/utils/frameBatcher';
import { extendReply, textPiece, writtenOf, type ReplyPiece } from '@/utils/replyPieces';

import {
  applyCapturedSources, applyVerificationPatch, type CapturedSourcesPatch, isCapturePending,
  isVerificationPending, markVerificationInterrupted, mergeImages, mergeStep, parseImages,
  type VerificationPatch, VERIFICATION_WAIT_MS,
} from './messageMetadata';
import { prepareOptimisticMessages, reconcilePersistedMessages } from './optimisticMessages';
import { fetchMessages, toConversationMessage } from '../api/conversationQueryData';

import type { ConversationLifecycleRegistry } from './lifecycleRegistry';
import type { QueryClient } from '@tanstack/react-query';

const pendingCancellationRequests = new Set<string>();

const setUiError = (error: unknown): void => {
  conversationUiStore.setState({ error: error instanceof Error ? error.message : String(error) });
};

const isUserInitiatedCancellation = (requestId: string, errorCode?: string): boolean =>
  pendingCancellationRequests.has(requestId)
  && errorCode === ErrorCode.CANCELLED;

/**
 * A turn from an Explorer thread carries what the Explorer shows: the open
 * file and the selected lines. Only while the Explorer is on that thread's
 * folder, since the paths are relative to it.
 */
const withExplorerFocus = (
  conversation: Conversation | undefined,
  toolPreferences: ToolPreferences | undefined
): ToolPreferences | undefined => {
  const root = conversation?.explorerRoot;
  const focus = root ? folderFocusFor(root) : null;
  if (!focus) return toolPreferences;
  // Every switch is optional on the wire: a turn sent without preferences
  // (a regenerate from the message menu) keeps the backend's defaults.
  return { ...toolPreferences, explorerFocus: focus } as ToolPreferences;
};

interface TurnLifecycleDependencies {
  queryClient: QueryClient;
  conversations: Conversation[];
  invalidateLists: () => Promise<void>;
  lifecycle: ConversationLifecycleRegistry;
  addRequestedId: (field: 'requestedLinkedConversationIds' | 'requestedWebSourceConversationIds' | 'requestedMembershipDocumentIds', id: string) => void;
}

export function useConversationTurnLifecycle({ queryClient, conversations, invalidateLists, addRequestedId, lifecycle }: TurnLifecycleDependencies) {
  const api = useApi();
  const runGeneration = useCallback(async (options: {
    conversationId: string;
    content: string;
    showUserBubble: boolean;
    invoke: (_requestId: string) => Promise<ApiResult<ChatResponse>>;
    onFailure?: (_error: string, _refreshed?: ConversationMessage[]) => void;
    retryContext?: OptimisticMessage['retryContext'];
    replacesFailedTempId?: string;
    ownsComposerWhenActiveNull?: boolean;
  }): Promise<GenerationOutcome> => {
    const {
      conversationId: requestConversationId, content, showUserBubble, invoke, onFailure,
      retryContext, replacesFailedTempId, ownsComposerWhenActiveNull = false,
    } = options;
    const state = conversationUiStore.getState();
    const ownsComposer = () => {
      const activeId = conversationUiStore.getState().activeConversationId;
      return activeId === requestConversationId || (activeId === null && ownsComposerWhenActiveNull);
    };
    if (state.inFlightGenerations.has(requestConversationId)) {
      setUiError('A response is already being generated for this conversation.');
      return 'busy';
    }

    let preparedMessages = state.optimisticMessages;
    if (showUserBubble) {
      try {
        preparedMessages = prepareOptimisticMessages(
          state.optimisticMessages, requestConversationId, content, replacesFailedTempId
        );
      } catch (error) {
        setUiError(error);
        // The submitter clears its input while awaiting us; return this unsent text.
        if (ownsComposer()) {
          conversationUiStore.setState({ composerDraft: content });
        } else {
          setDraft(conversationDraftKey(requestConversationId), content);
        }
        return 'failed';
      }
    }
    const requestId = crypto.randomUUID();
    let lifecycleCancelled = false;
    const ownsTurn = () => !lifecycleCancelled
      && conversationUiStore.getState().inFlightGenerations.get(requestConversationId) === requestId;
    const userTempId = crypto.randomUUID();
    const assistantTempId = crypto.randomUUID();
    const now = new Date().toISOString();
    const userMessage: OptimisticMessage = {
      tempId: userTempId,
      requestId,
      conversationId: requestConversationId,
      content,
      role: 'user',
      status: 'pending',
      createdAt: now,
      ...(retryContext ? { retryContext } : {}),
      // The bubble shows its pictures before the saved message arrives.
      ...(retryContext?.attachmentImages ? { images: retryContext.attachmentImages } : {}),
    };
    const assistantMessage: OptimisticMessage = {
      tempId: assistantTempId,
      conversationId: requestConversationId,
      content: '',
      role: 'assistant',
      status: 'pending',
      createdAt: now,
    };
    conversationUiStore.setState(current => {
      const optimisticMessages = new Map(preparedMessages);
      if (showUserBubble) optimisticMessages.set(userTempId, userMessage);
      optimisticMessages.set(assistantTempId, assistantMessage);
      const inFlightGenerations = new Map(current.inFlightGenerations);
      inFlightGenerations.set(requestConversationId, requestId);
      const liveRetrieval = new Map(current.liveRetrieval);
      liveRetrieval.delete(requestConversationId);
      const liveSteps = new Map(current.liveSteps);
      liveSteps.delete(requestConversationId);
      const liveModel = new Map(current.liveModel);
      liveModel.delete(requestConversationId);
      return { optimisticMessages, inFlightGenerations, liveRetrieval, liveSteps, liveModel, error: null };
    });

    const settleOptimisticMessages = (error?: string, refreshed?: ConversationMessage[]) => {
      if (!ownsTurn()) return;
      conversationUiStore.setState(current => {
        const optimisticMessages = new Map(current.optimisticMessages);
        if (error && showUserBubble) {
          const failed = optimisticMessages.get(userTempId);
          if (failed) {
            optimisticMessages.set(userTempId, { ...failed, status: 'failed', error });
          }
        } else {
          optimisticMessages.delete(userTempId);
        }
        optimisticMessages.delete(assistantTempId);
        return {
          optimisticMessages,
          ...(error ? { error } : {}),
        };
      });
      if (error) onFailure?.(error, refreshed);
    };

    let unlisten: (() => void) | undefined;
    let pendingStreamParts: ReplyPiece[] = [];
    const flushStreamContent = () => {
      const parts = pendingStreamParts;
      pendingStreamParts = [];
      if (parts.length === 0 || lifecycleCancelled) return;
      conversationUiStore.setState(current => {
        const optimisticMessages = new Map(current.optimisticMessages);
        const existing = optimisticMessages.get(assistantTempId);
        if (!existing) return current;
        optimisticMessages.set(assistantTempId, {
          ...existing,
          content: existing.content + parts.map(writtenOf).join(''),
          reply: extendReply(existing.reply ?? [], parts),
        });
        return { optimisticMessages };
      });
    };
    const streamBatcher = createFrameBatcher(flushStreamContent);
    // The answer returns before its cited pages are captured and before its
    // grounding check finishes; both arrive on this same channel afterwards.
    // The listener stays up for them after the turn settles, and only for them.
    let settled = false;
    let awaitingCapture = false;
    let awaitingVerification = false;
    let verificationConversationId = requestConversationId;
    let verificationTimer: ReturnType<typeof setTimeout> | undefined;
    let readyCapture: CapturedSourcesPatch | null = null;
    let readyVerification: VerificationPatch | null = null;
    let disposed = false;
    let unregisterLifecycle: (() => void) | undefined;
    const disposeResources = () => {
      disposed = true;
      pendingStreamParts = [];
      streamBatcher.cancel();
      if (verificationTimer) clearTimeout(verificationTimer);
      unlisten?.();
      unlisten = undefined;
    };
    const cancelLifecycle = () => {
      lifecycleCancelled = true;
      disposeResources();
    };
    const stopListening = () => {
      disposeResources();
      unregisterLifecycle?.();
      unregisterLifecycle = undefined;
    };
    unregisterLifecycle = lifecycle.register(requestConversationId, cancelLifecycle);
    try {
      unlisten = await listen<ChatStreamEventDto>('llm-stream', event => {
        const payload = event.payload;
        if (disposed) return;
        // Matched on the request alone: a turn that created its conversation
        // reports the conversation's real id, not the one it was asked for.
        if (payload.requestId !== requestId) return;
        if (!awaitingVerification && !awaitingCapture && !ownsTurn()) return;
        if (payload.status === ChatStreamStatus.Captured && payload.captured) {
          const patch: CapturedSourcesPatch = {
            messageId: payload.captured.messageId,
            sources: payload.captured.sources,
          };
          readyCapture = patch;
          queryClient.setQueryData<ConversationMessage[]>(
            conversationKeys.messages(payload.conversationId),
            current => (current ? applyCapturedSources(current, patch) : current)
          );
          awaitingCapture = false;
          if (settled && !awaitingVerification) stopListening();
          return;
        }
        if (payload.status === ChatStreamStatus.Verification && payload.verification) {
          const patch: VerificationPatch = {
            messageId: payload.verification.messageId,
            verification: payload.verification.verification,
            turn: payload.verification.turn ?? undefined,
            reply: payload.verification.reply ?? undefined,
          };
          readyVerification = patch;
          queryClient.setQueryData<ConversationMessage[]>(
            conversationKeys.messages(payload.conversationId),
            current => (current ? applyVerificationPatch(current, patch) : current)
          );
          awaitingVerification = false;
          if (settled && !awaitingCapture) stopListening();
          return;
        }
        if (payload.conversationId !== requestConversationId) return;
        if (payload.done) return;
        // Pictures arrive with the step that found them, before the text that
        // shows them; the answer resolves its `img-N` refs against this list.
        const images = parseImages(payload.images);
        if (images.length > 0) {
          conversationUiStore.setState(current => {
            const existing = current.optimisticMessages.get(assistantTempId);
            if (!existing) return current;
            const optimisticMessages = new Map(current.optimisticMessages);
            optimisticMessages.set(assistantTempId, { ...existing, images: mergeImages(existing.images, images) });
            return { optimisticMessages };
          });
        }
        // The model the turn is pinned to arrives once, before the first
        // token, so the reader knows what is answering from the start.
        if (payload.model) {
          const parsed = TurnModelSchema.safeParse(payload.model);
          if (parsed.success) {
            conversationUiStore.setState(current => {
              const liveModel = new Map(current.liveModel);
              liveModel.set(requestConversationId, parsed.data);
              return { liveModel };
            });
          }
          // The model may just have loaded, perhaps on the CPU; once the turn
          // ends, the composer reads that from the loaded list.
          void queryClient.invalidateQueries({ queryKey: LOADED_MODELS_QUERY_KEY });
        }
        // A round can run for minutes without a single character of text. The
        // steps are the only thing distinguishing "still working" from "hung",
        // and unlike the note they replace they are kept: the same list is
        // persisted with the answer.
        if (payload.status === 'step' && payload.step) {
          const parsed = TurnStepSchema.safeParse(payload.step);
          if (parsed.success) {
            conversationUiStore.setState(current => {
              const liveSteps = new Map(current.liveSteps);
              liveSteps.set(
                requestConversationId,
                mergeStep(liveSteps.get(requestConversationId), parsed.data)
              );
              return { liveSteps };
            });
          }
          return;
        }
        // Tool searches can update the initial retrieval trace during generation.
        if (payload.status === 'retrieval' && payload.retrieval) {
          const parsed = RetrievalTraceSchema.safeParse(payload.retrieval);
          if (parsed.success) {
            conversationUiStore.setState(current => {
              const liveRetrieval = new Map(current.liveRetrieval);
              liveRetrieval.set(requestConversationId, parsed.data);
              return { liveRetrieval };
            });
          }
          return;
        }
        // A retry is a step of its own now. It used to arrive as text and
        // overwrite the bubble, so a turn that recovered showed the retry
        // notice where its answer should have been.
        if (payload.reference) {
          pendingStreamParts.push({ type: 'reference', reference: payload.reference });
          streamBatcher.schedule();
          return;
        }
        if (!payload.content) return;
        pendingStreamParts.push(textPiece(payload.content));
        streamBatcher.schedule();
      });

      if (disposed || !ownsTurn()) return 'cancelled';
      const result = await invoke(requestId);
      if (!ownsTurn()) return 'cancelled';
      // Do not let a fast terminal response drop the final few queued tokens.
      streamBatcher.flush();
      if (!result.ok) {
        if (isUserInitiatedCancellation(requestId, result.details?.code)) {
          const refreshed = await fetchMessages(requestConversationId, api);
          if (!ownsTurn()) return 'cancelled';
          queryClient.setQueryData(conversationKeys.messages(requestConversationId), refreshed);
          conversationUiStore.setState(current => {
            const optimisticMessages = reconcilePersistedMessages(
              current.optimisticMessages, requestConversationId, refreshed
            );
            return optimisticMessages === current.optimisticMessages ? current : { optimisticMessages };
          });
          settleOptimisticMessages();
          // A stop during retrieval ends the turn before the backend has
          // persisted the question, so the bubble we just dropped was its only
          // copy. Hand it back to the composer rather than lose it.
          const lastUser = [...refreshed].reverse().find(message => message.role === 'user');
          const questionLost = showUserBubble && lastUser?.content !== content;
          if (questionLost) {
            if (ownsComposer()) {
              conversationUiStore.setState(current => (
                current.composerDraft
                  ? { error: null }
                  : { error: null, composerDraft: content }
              ));
            } else {
              const draftKey = conversationDraftKey(requestConversationId);
              if (!readDraft(draftKey)) {
                setDraft(draftKey, content);
              }
              conversationUiStore.setState({ error: null });
            }
          } else {
            conversationUiStore.setState({ error: null });
          }
          return 'cancelled';
        }
        const detail: unknown = result.details?.details;
        const errorMessage = typeof detail === 'string' && detail.trim() ? detail : result.error;
        // A failed provider call can still have persisted the question. Replace
        // only the optimistic copy carrying that exact request id, and read the
        // refreshed transcript before deciding whether regenerate lost the prompt.
        let refreshed: ConversationMessage[] | undefined;
        try {
          const fetched = await fetchMessages(requestConversationId, api);
          if (ownsTurn()) {
            refreshed = fetched;
            queryClient.setQueryData(conversationKeys.messages(requestConversationId), fetched);
          }
        } catch { /* Keep the unsaved prompt when its persistence is unknown. */ }
        settleOptimisticMessages(errorMessage, refreshed);
        if (refreshed && ownsTurn()) {
          conversationUiStore.setState(current => {
            const optimisticMessages = reconcilePersistedMessages(
              current.optimisticMessages, requestConversationId, refreshed
            );
            return optimisticMessages === current.optimisticMessages ? current : { optimisticMessages };
          });
        }
        return 'failed';
      }

      const raw = result.data as typeof result.data & {
        conversation_id?: string;
        sources?: SourceWithMetadata[];
      };
      const responseId = raw.conversationId ?? raw.conversation_id;
      verificationConversationId = responseId ?? requestConversationId;
      if (!responseId) {
        settleOptimisticMessages('Chat response missing conversation ID. Please try again.');
        return 'failed';
      }
      if (responseId !== requestConversationId) {
        unregisterLifecycle?.();
        unregisterLifecycle = lifecycle.register(responseId, cancelLifecycle);
        migrateStagedFiles(requestConversationId, responseId);
      }
      // The capture and the check may have landed while the response was on
      // its way; the response itself was read before they did.
      const persistedMessages = raw.messages.map(toConversationMessage);
      const answered = [...persistedMessages].reverse().find(message => message.role === 'assistant');
      if (answered && raw.sources?.length && !answered.sources?.length) {
        answered.sources = parseSources(raw.sources);
      }
      let responseMessages = readyCapture
        ? applyCapturedSources(persistedMessages, readyCapture)
        : persistedMessages;
      if (readyVerification) responseMessages = applyVerificationPatch(responseMessages, readyVerification);
      const lastAssistant = [...responseMessages].reverse().find(message => message.role === 'assistant');
      settled = true;
      awaitingCapture = isCapturePending(lastAssistant) && !readyCapture;
      awaitingVerification = isVerificationPending(lastAssistant) && !readyVerification;
      queryClient.setQueryData(conversationKeys.messages(responseId), responseMessages);
      queryClient.setQueriesData<Conversation[]>({ queryKey: conversationKeys.lists }, current => {
        if (!current) return current;
        const existing = current.find(item => item.id === responseId);
        if (existing) {
          return current.map(item => item.id === responseId
            ? { ...item, updatedAt: new Date().toISOString() }
            : item);
        }
        // A known conversation can be absent because it is a tangent or the
        // list is filtered. Only a newly created id belongs in this fallback.
        if (responseId === requestConversationId) return current;
        return [{
          id: responseId,
          title: createDefaultConversationTitle(),
          updatedAt: new Date().toISOString(),
        }, ...current];
      });
      conversationUiStore.setState(current => {
        const optimisticMessages = new Map(current.optimisticMessages);
        optimisticMessages.delete(userTempId);
        optimisticMessages.delete(assistantTempId);
        // Adopting the id is only right for a turn that created the
        // conversation. Doing it unconditionally yanked the user back to a
        // finished turn they had already navigated away from.
        const created = responseId !== requestConversationId;
        return created
          ? { activeConversationId: responseId, optimisticMessages }
          : { optimisticMessages };
      });
      addRequestedId('requestedLinkedConversationIds', responseId);
      await Promise.all([
        invalidateLists(),
        queryClient.invalidateQueries({ queryKey: conversationKeys.linkedDocuments(responseId) }),
      ]);
      return ownsTurn() ? 'answered' : 'cancelled';
    } catch (error) {
      streamBatcher.flush();
      settleOptimisticMessages(error instanceof Error ? error.message : String(error));
      return 'failed';
    } finally {
      streamBatcher.cancel();
      streamBatcher.flush();
      if ((awaitingVerification || awaitingCapture) && unlisten) {
        // A check that never reports must not leave the badge on "Checking…"
        // until the conversation is reopened: mark it interrupted and stop.
        const pendingMessages = conversationKeys.messages(verificationConversationId);
        verificationTimer = setTimeout(() => {
          queryClient.setQueryData<ConversationMessage[]>(pendingMessages, current =>
            current ? markVerificationInterrupted(current) : current
          );
          stopListening();
        }, VERIFICATION_WAIT_MS);
      } else {
        stopListening();
      }
      pendingCancellationRequests.delete(requestId);
      conversationUiStore.setState(current => {
        if (current.inFlightGenerations.get(requestConversationId) !== requestId) return current;
        let optimisticMessages: Map<string, OptimisticMessage> | undefined;
        if (lifecycleCancelled) {
          optimisticMessages = new Map(current.optimisticMessages);
          const interrupted = optimisticMessages.get(userTempId);
          if (showUserBubble && interrupted) {
            optimisticMessages.set(userTempId, {
              ...interrupted,
              status: 'failed',
              error: 'The chat closed before this message finished. Try again to resend it.',
            });
          } else {
            optimisticMessages.delete(userTempId);
          }
          optimisticMessages.delete(assistantTempId);
        }
        const inFlightGenerations = new Map(current.inFlightGenerations);
        inFlightGenerations.delete(requestConversationId);
        const liveRetrieval = new Map(current.liveRetrieval);
        liveRetrieval.delete(requestConversationId);
        const liveSteps = new Map(current.liveSteps);
        liveSteps.delete(requestConversationId);
        const liveModel = new Map(current.liveModel);
        liveModel.delete(requestConversationId);
        return {
          inFlightGenerations, liveRetrieval, liveSteps, liveModel,
          ...(optimisticMessages ? { optimisticMessages } : {}),
        };
      });
      if (lifecycleCancelled) {
        void queryClient.invalidateQueries({ queryKey: conversationKeys.messages(requestConversationId) });
      }
    }
  }, [addRequestedId, api, invalidateLists, lifecycle, queryClient]);

  const sendMessage = useCallback(async (
    content: string,
    conversationId?: string | null,
    toolPreferences?: ToolPreferences,
    attachmentNames?: string[],
    attachmentDocumentIds?: string[],
    attachmentImages?: ChatImage[]
  ) => {
    const state = conversationUiStore.getState();
    const usedFallback = conversationId == null && state.activeConversationId == null;
    // The fallback is a Chat conversation: a bound chat is never continued
    // away from what it is bound to.
    const requestConversationId = conversationId
      ?? state.activeConversationId
      ?? conversations.find(conversation => !isBoundChat(conversation))?.id
      ?? null;
    if (!requestConversationId) {
      setUiError('No active conversation selected. Create or select a conversation first.');
      return;
    }
    toolPreferences = withExplorerFocus(
      conversations.find(conversation => conversation.id === requestConversationId)
        ?? queryClient.getQueryData<Conversation>(conversationKeys.detail(requestConversationId)),
      toolPreferences
    );
    return runGeneration({
      conversationId: requestConversationId,
      content,
      showUserBubble: true,
      ownsComposerWhenActiveNull: usedFallback,
      invoke: requestId => api.chatWithConversation(
        requestConversationId,
        content,
        toolPreferences,
        requestId,
        attachmentNames,
        attachmentDocumentIds,
        attachmentImages?.map(image => image.id)
      ),
      retryContext: {
        ...(toolPreferences ? { toolPreferences } : {}),
        ...(attachmentNames ? { attachmentNames } : {}),
        ...(attachmentDocumentIds ? { attachmentDocumentIds } : {}),
        ...(attachmentImages ? { attachmentImages } : {}),
      },
    });
  }, [api, conversations, queryClient, runGeneration]);

  const retryFailedMessage = useCallback(async (tempId: string) => {
    const failed = conversationUiStore.getState().optimisticMessages.get(tempId);
    if (failed?.role !== 'user' || failed.status !== 'failed') return;
    await runGeneration({
      conversationId: failed.conversationId,
      content: failed.content,
      showUserBubble: true,
      retryContext: failed.retryContext,
      replacesFailedTempId: tempId,
      invoke: requestId => api.chatWithConversation(
        failed.conversationId,
        failed.content,
        failed.retryContext?.toolPreferences,
        requestId,
        failed.retryContext?.attachmentNames,
        failed.retryContext?.attachmentDocumentIds,
        failed.retryContext?.attachmentImages?.map(image => image.id)
      ),
    });
  }, [api, runGeneration]);

  /**
   * Re-run the last user message.
   *
   * The backend lifts the question off the thread and re-persists it, so no
   * user bubble is pushed here. If generation fails it hands the question back
   * through `onFailure` so the caller can put it in the composer — a
   * regenerate must never cost the user their question.
   *
   * Returns how the turn ended, so callers announce neither an answer that
   * never arrived nor a failure that never happened.
   */
  const regenerateResponse = useCallback(async (
    conversationId: string,
    { toolPreferences, model }: RegenerateOptions = {}
  ): Promise<GenerationOutcome> => {
    const messages = queryClient.getQueryData<ConversationMessage[]>(
      conversationKeys.messages(conversationId)
    ) ?? [];
    const lastUser = [...messages].reverse().find(message => message.role === 'user');
    return runGeneration({
      conversationId,
      content: lastUser?.content ?? '',
      showUserBubble: false,
      invoke: requestId => api.regenerateResponse(
        conversationId,
        withExplorerFocus(conversations.find(conversation => conversation.id === conversationId)
          ?? queryClient.getQueryData<Conversation>(conversationKeys.detail(conversationId)), toolPreferences),
        requestId,
        model
      ),
      onFailure: (_error, refreshed) => {
        const lastRefreshed = refreshed?.[refreshed.length - 1];
        const restoredInThread =
          lastRefreshed?.role === 'user' && lastRefreshed.status === 'failed';
        if (!restoredInThread && lastUser?.content && conversationUiStore.getState().activeConversationId === conversationId) {
          conversationUiStore.setState({ composerDraft: lastUser.content });
        }
      },
    });
  }, [api, conversations, queryClient, runGeneration]);

  /**
   * Drop every message after `messageId` (and it too when `inclusive`).
   * Replaces the message cache with what the server says survived.
   */
  const cancelGeneration = useCallback(async (conversationId?: string | null) => {
    const state = conversationUiStore.getState();
    const id = conversationId ?? state.activeConversationId;
    if (!id) return;
    const requestId = state.inFlightGenerations.get(id);
    if (!requestId) return;
    pendingCancellationRequests.add(requestId);
    const result = await api.cancelConversationGeneration(id, requestId);
    if (!result.ok) {
      pendingCancellationRequests.delete(requestId);
      setUiError(result.error);
    }
  }, [api]);


  return { sendMessage, retryFailedMessage, regenerateResponse, cancelGeneration };
}
