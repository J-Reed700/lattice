import { useStagedPicturesStore } from '@/features/chat/images/stagedPictures';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { migrateStagedFiles } from '@/features/chat/stores/stagedFilesStore';
import { LOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useLoadedModels';
import type { ApiClient } from '@/lib/api';
import type { ChatResponse, ChatStreamEventDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { parseSources } from '@/shared/conversations/sourceMetadata';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import type {
  ChatImage, Conversation, ConversationMessage, OptimisticMessage, SourceWithMetadata,
} from '@/types/conversation';
import { RetrievalTraceSchema, TurnModelSchema, TurnStepSchema } from '@/types/conversation';
import { ChatStreamStatus } from '@/types/events';
import { createDefaultConversationTitle } from '@/utils/conversationTitles';
import { textPiece, type ReplyPiece } from '@/utils/replyPieces';

import { isScopedConversation } from './conversationActionHelpers';
import {
  applyCapturedSources, applyVerificationPatch, type CapturedSourcesPatch, isCapturePending,
  isVerificationPending, mergeImages, mergeStep, parseImages, type VerificationPatch,
} from './messageMetadata';
import { reconcilePersistedMessages } from './optimisticMessages';
import { fetchMessages, toConversationMessage } from '../api/conversationQueryData';

import type { ConversationLifecycleRegistry } from './lifecycleRegistry';
import type { QueryClient } from '@tanstack/react-query';

/** Zero-copy backward lookup for the latest message of a given role. */
export function findLastMessageByRole(
  messages: readonly ConversationMessage[],
  role: 'user' | 'assistant'
): ConversationMessage | undefined {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    if (messages[i]?.role === role) return messages[i];
  }
  return undefined;
}

export function beginOptimisticTurn(params: {
  preparedMessages: Map<string, OptimisticMessage>;
  requestConversationId: string;
  requestId: string;
  showUserBubble: boolean;
  userTempId: string;
  userMessage: OptimisticMessage;
  assistantTempId: string;
  assistantMessage: OptimisticMessage;
  scoped?: boolean;
}): void {
  const {
    preparedMessages, requestConversationId, requestId, showUserBubble,
    userTempId, userMessage, assistantTempId, assistantMessage, scoped = false,
  } = params;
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
    if (scoped || isScopedConversation(requestConversationId)) {
      const scopedErrors = new Map(current.scopedErrors);
      scopedErrors.delete(requestConversationId);
      return { optimisticMessages, inFlightGenerations, liveRetrieval, liveSteps, liveModel, scopedErrors };
    }
    return { optimisticMessages, inFlightGenerations, liveRetrieval, liveSteps, liveModel, error: null };
  });
}

export function clearInFlightTurnState(params: {
  requestConversationId: string;
  requestId: string;
  lifecycleCancelled: boolean;
  showUserBubble: boolean;
  userTempId: string;
  assistantTempId: string;
}): void {
  const {
    requestConversationId, requestId, lifecycleCancelled,
    showUserBubble, userTempId, assistantTempId,
  } = params;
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
}

export interface StreamEventState {
  settled: boolean;
  awaitingCapture: boolean;
  awaitingVerification: boolean;
  readyCapture: CapturedSourcesPatch | null;
  readyVerification: VerificationPatch | null;
  verificationConversationId: string;
}

export function applyTurnStreamPayload(params: {
  payload: ChatStreamEventDto;
  requestId: string;
  requestConversationId: string;
  assistantTempId: string;
  streamState: StreamEventState;
  ownsTurn: () => boolean;
  queryClient: QueryClient;
  enqueuePart: (part: ReplyPiece) => void;
  stopListening: () => void;
}): void {
  const {
    payload, requestId, requestConversationId, assistantTempId,
    streamState, ownsTurn, queryClient, enqueuePart, stopListening,
  } = params;

  // Matched on the request alone: a turn that created its conversation
  // reports the conversation's real id, not the one it was asked for.
  if (payload.requestId !== requestId) return;
  if (!streamState.awaitingVerification && !streamState.awaitingCapture && !ownsTurn()) return;

  if (payload.status === ChatStreamStatus.Captured && payload.captured) {
    const patch: CapturedSourcesPatch = {
      messageId: payload.captured.messageId,
      sources: payload.captured.sources,
    };
    streamState.readyCapture = patch;
    queryClient.setQueryData<ConversationMessage[]>(
      conversationKeys.messages(payload.conversationId),
      current => (current ? applyCapturedSources(current, patch) : current)
    );
    streamState.awaitingCapture = false;
    if (streamState.settled && !streamState.awaitingVerification) stopListening();
    return;
  }

  if (payload.status === ChatStreamStatus.Verification && payload.verification) {
    const patch: VerificationPatch = {
      messageId: payload.verification.messageId,
      verification: payload.verification.verification,
      turn: payload.verification.turn ?? undefined,
      reply: payload.verification.reply ?? undefined,
    };
    streamState.readyVerification = patch;
    queryClient.setQueryData<ConversationMessage[]>(
      conversationKeys.messages(payload.conversationId),
      current => (current ? applyVerificationPatch(current, patch) : current)
    );
    streamState.awaitingVerification = false;
    if (streamState.settled && !streamState.awaitingCapture) stopListening();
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
    enqueuePart({ type: 'reference', reference: payload.reference });
    return;
  }
  if (!payload.content) return;
  enqueuePart(textPiece(payload.content));
}

export async function reconcileCancelledTurn(params: {
  requestConversationId: string;
  content: string;
  showUserBubble: boolean;
  attachmentImages?: readonly ChatImage[];
  api: ApiClient;
  queryClient: QueryClient;
  ownsTurn: () => boolean;
  ownsComposer: () => boolean;
  settleOptimisticMessages: (error?: string, refreshed?: ConversationMessage[]) => void;
  scoped?: boolean;
}): Promise<void> {
  const {
    requestConversationId, content, showUserBubble, attachmentImages, api,
    queryClient, ownsTurn, ownsComposer, settleOptimisticMessages, scoped = false,
  } = params;
  const refreshed = await fetchMessages(requestConversationId, api);
  if (!ownsTurn()) return;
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
  const isScoped = scoped || isScopedConversation(requestConversationId);
  const clearScopedOrGlobalError = (current: { scopedErrors?: Map<string, string> }) => {
    if (isScoped) {
      const scopedErrors = new Map(current.scopedErrors);
      scopedErrors.delete(requestConversationId);
      return { scopedErrors };
    }
    return { error: null };
  };
  const lastUser = findLastMessageByRole(refreshed, 'user');
  const questionLost = showUserBubble && lastUser?.content !== content;
  if (questionLost) {
    if (attachmentImages?.length) {
      useStagedPicturesStore.getState().add(requestConversationId, attachmentImages);
    }
    if (ownsComposer()) {
      conversationUiStore.setState(current => (
        current.composerDraft
          ? clearScopedOrGlobalError(current)
          : { ...clearScopedOrGlobalError(current), composerDraft: content }
      ));
    } else {
      const draftKey = conversationDraftKey(requestConversationId);
      if (!readDraft(draftKey)) {
        setDraft(draftKey, content);
      }
      conversationUiStore.setState(current => clearScopedOrGlobalError(current));
    }
  } else {
    conversationUiStore.setState(current => clearScopedOrGlobalError(current));
  }
}

export async function reconcileFailedTurn(params: {
  requestConversationId: string;
  errorMessage: string;
  api: ApiClient;
  queryClient: QueryClient;
  ownsTurn: () => boolean;
  settleOptimisticMessages: (error?: string, refreshed?: ConversationMessage[]) => void;
}): Promise<void> {
  const {
    requestConversationId, errorMessage, api, queryClient, ownsTurn, settleOptimisticMessages,
  } = params;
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
}

export async function adoptTurnResponse(params: {
  data: ChatResponse;
  requestConversationId: string;
  userTempId: string;
  assistantTempId: string;
  streamState: StreamEventState;
  lifecycle: ConversationLifecycleRegistry;
  cancelLifecycle: () => void;
  replaceLifecycleRegistration: (unregister: () => void) => void;
  queryClient: QueryClient;
  invalidateLists: () => Promise<void>;
  addRequestedId: (
    field: 'requestedLinkedConversationIds' | 'requestedWebSourceConversationIds' | 'requestedMembershipDocumentIds',
    id: string
  ) => void;
  settleOptimisticMessages: (error?: string, refreshed?: ConversationMessage[]) => void;
}): Promise<boolean> {
  const {
    data, requestConversationId, userTempId, assistantTempId, streamState,
    lifecycle, cancelLifecycle, replaceLifecycleRegistration, queryClient,
    invalidateLists, addRequestedId, settleOptimisticMessages,
  } = params;
  const raw = data as ChatResponse & {
    conversation_id?: string;
    sources?: SourceWithMetadata[];
  };
  const responseId = raw.conversationId ?? raw.conversation_id;
  streamState.verificationConversationId = responseId ?? requestConversationId;
  if (!responseId) {
    settleOptimisticMessages('Chat response missing conversation ID. Please try again.');
    return false;
  }
  if (responseId !== requestConversationId) {
    replaceLifecycleRegistration(lifecycle.register(responseId, cancelLifecycle));
    migrateStagedFiles(requestConversationId, responseId);
  }
  // The capture and the check may have landed while the response was on
  // its way; the response itself was read before they did.
  const persistedMessages = raw.messages.map(toConversationMessage);
  const answered = findLastMessageByRole(persistedMessages, 'assistant');
  if (answered && raw.sources?.length && !answered.sources?.length) {
    answered.sources = parseSources(raw.sources);
  }
  let responseMessages = streamState.readyCapture
    ? applyCapturedSources(persistedMessages, streamState.readyCapture)
    : persistedMessages;
  if (streamState.readyVerification) {
    responseMessages = applyVerificationPatch(responseMessages, streamState.readyVerification);
  }
  const lastAssistant = findLastMessageByRole(responseMessages, 'assistant');
  streamState.settled = true;
  streamState.awaitingCapture = isCapturePending(lastAssistant) && !streamState.readyCapture;
  streamState.awaitingVerification =
    isVerificationPending(lastAssistant) && !streamState.readyVerification;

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
  return true;
}
