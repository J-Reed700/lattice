import { useCallback } from 'react';

import { listen } from '@tauri-apps/api/event';

import { useApi } from '@/contexts/ApiContext';
import { useStagedPicturesStore } from '@/features/chat/images/stagedPictures';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import type { ChatResponse, ChatStreamEventDto } from '@/lib/bindings';
import { isBoundChat } from '@/shared/conversations/boundChats';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { GenerationOutcome, RegenerateOptions } from '@/shared/conversations/conversationsStore.types';
import { conversationDraftKey, setDraft } from '@/shared/drafts/drafts';
import type { ApiResult } from '@/types';
import { ErrorCode } from '@/types/api/errorCodes';
import type {
  ChatImage, Conversation, ConversationMessage, OptimisticMessage, ToolPreferences,
} from '@/types/conversation';
import { createFrameBatcher } from '@/utils/frameBatcher';
import { extendReply, writtenOf, type ReplyPiece } from '@/utils/replyPieces';

import { isScopedConversation, setUiError } from './conversationActionHelpers';
import { markVerificationInterrupted, VERIFICATION_WAIT_MS } from './messageMetadata';
import { prepareOptimisticMessages } from './optimisticMessages';
import { withSurfaceFocus } from './turnFocus';
import {
  adoptTurnResponse,
  applyTurnStreamPayload,
  beginOptimisticTurn,
  clearInFlightTurnState,
  findLastMessageByRole,
  reconcileCancelledTurn,
  reconcileFailedTurn,
  type StreamEventState,
} from './turnLifecycleHelpers';

import type { ConversationLifecycleRegistry } from './lifecycleRegistry';
import type { QueryClient } from '@tanstack/react-query';

const pendingCancellationRequests = new Set<string>();

const isUserInitiatedCancellation = (requestId: string, errorCode?: string): boolean =>
  pendingCancellationRequests.has(requestId)
  && errorCode === ErrorCode.CANCELLED;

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
    const startedAsScoped = isScopedConversation(requestConversationId);
    const ownsComposer = () => {
      const activeId = conversationUiStore.getState().activeConversationId;
      return activeId === requestConversationId || (activeId === null && ownsComposerWhenActiveNull);
    };
    if (state.inFlightGenerations.has(requestConversationId)) {
      if (retryContext?.attachmentImages?.length) {
        useStagedPicturesStore.getState().add(requestConversationId, retryContext.attachmentImages);
      }
      setUiError('A response is already being generated for this conversation.', requestConversationId, { scopedAtStart: startedAsScoped });
      return 'busy';
    }

    let preparedMessages = state.optimisticMessages;
    if (showUserBubble) {
      try {
        preparedMessages = prepareOptimisticMessages(
          state.optimisticMessages, requestConversationId, content, replacesFailedTempId
        );
      } catch (error) {
        setUiError(error, requestConversationId, { scopedAtStart: startedAsScoped });
        // The submitter clears its input while awaiting us; return this unsent text and pictures.
        if (retryContext?.attachmentImages?.length) {
          useStagedPicturesStore.getState().add(requestConversationId, retryContext.attachmentImages);
        }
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
    beginOptimisticTurn({
      preparedMessages,
      requestConversationId,
      requestId,
      showUserBubble,
      userTempId,
      userMessage,
      assistantTempId,
      assistantMessage,
      scoped: startedAsScoped,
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
        if (!error) {
          return { optimisticMessages };
        }
        if (isScopedConversation(requestConversationId)) {
          const scopedErrors = new Map(current.scopedErrors);
          scopedErrors.set(requestConversationId, error);
          return { optimisticMessages, scopedErrors };
        }
        if (startedAsScoped) {
          return { optimisticMessages };
        }
        return { optimisticMessages, error };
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
    const streamState: StreamEventState = {
      settled: false,
      awaitingCapture: false,
      awaitingVerification: false,
      readyCapture: null,
      readyVerification: null,
      verificationConversationId: requestConversationId,
    };
    let verificationTimer: ReturnType<typeof setTimeout> | undefined;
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
        if (disposed) return;
        applyTurnStreamPayload({
          payload: event.payload,
          requestId,
          requestConversationId,
          assistantTempId,
          streamState,
          ownsTurn,
          queryClient,
          enqueuePart: part => {
            pendingStreamParts.push(part);
            streamBatcher.schedule();
          },
          stopListening,
        });
      });

      if (disposed || !ownsTurn()) return 'cancelled';
      const result = await invoke(requestId);
      if (!ownsTurn()) return 'cancelled';
      // Do not let a fast terminal response drop the final few queued tokens.
      streamBatcher.flush();
      if (!result.ok) {
        if (isUserInitiatedCancellation(requestId, result.details?.code)) {
          await reconcileCancelledTurn({
            requestConversationId,
            content,
            showUserBubble,
            attachmentImages: retryContext?.attachmentImages,
            api,
            queryClient,
            ownsTurn,
            ownsComposer,
            settleOptimisticMessages,
            scoped: startedAsScoped,
          });
          return 'cancelled';
        }
        const detail: unknown = result.details?.details;
        const errorMessage = typeof detail === 'string' && detail.trim() ? detail : result.error;
        await reconcileFailedTurn({
          requestConversationId,
          errorMessage,
          api,
          queryClient,
          ownsTurn,
          settleOptimisticMessages,
        });
        return 'failed';
      }

      const adopted = await adoptTurnResponse({
        data: result.data,
        requestConversationId,
        userTempId,
        assistantTempId,
        streamState,
        lifecycle,
        cancelLifecycle,
        replaceLifecycleRegistration: nextUnregister => {
          unregisterLifecycle?.();
          unregisterLifecycle = nextUnregister;
        },
        queryClient,
        invalidateLists,
        addRequestedId,
        settleOptimisticMessages,
      });
      if (!adopted) return 'failed';
      return ownsTurn() ? 'answered' : 'cancelled';
    } catch (error) {
      streamBatcher.flush();
      settleOptimisticMessages(error instanceof Error ? error.message : String(error));
      return 'failed';
    } finally {
      streamBatcher.cancel();
      streamBatcher.flush();
      if ((streamState.awaitingVerification || streamState.awaitingCapture) && unlisten) {
        // A check that never reports must not leave the badge on "Checking…"
        // until the conversation is reopened: mark it interrupted and stop.
        const pendingMessages = conversationKeys.messages(streamState.verificationConversationId);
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
      clearInFlightTurnState({
        requestConversationId,
        requestId,
        lifecycleCancelled,
        showUserBubble,
        userTempId,
        assistantTempId,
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
    toolPreferences = withSurfaceFocus(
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
    const lastUser = findLastMessageByRole(messages, 'user');
    return runGeneration({
      conversationId,
      content: lastUser?.content ?? '',
      showUserBubble: false,
      invoke: requestId => api.regenerateResponse(
        conversationId,
        withSurfaceFocus(conversations.find(conversation => conversation.id === conversationId)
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

  /** Cancel the active generation for a conversation, if one is in flight. */
  const cancelGeneration = useCallback(async (conversationId?: string | null) => {
    const state = conversationUiStore.getState();
    const id = conversationId ?? state.activeConversationId;
    if (!id) return;
    const requestId = state.inFlightGenerations.get(id);
    if (!requestId) return;
    const startedAsScoped = isScopedConversation(id);
    pendingCancellationRequests.add(requestId);
    const result = await api.cancelConversationGeneration(id, requestId);
    if (!result.ok) {
      pendingCancellationRequests.delete(requestId);
      setUiError(result.error, id, { scopedAtStart: startedAsScoped });
    }
  }, [api]);

  return { sendMessage, retryFailedMessage, regenerateResponse, cancelGeneration };
}
