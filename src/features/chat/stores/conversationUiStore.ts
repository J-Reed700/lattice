import { create } from 'zustand';

import type { ConversationFilterMode } from '@/shared/conversations/conversationsStore.types';
import type { OptimisticMessage, RetrievalTrace, TurnModel, TurnStep } from '@/types/conversation';

export interface ConversationUiState {
  selectedSpaceId: string | null;
  filterMode: ConversationFilterMode;
  searchQuery: string;
  activeConversationId: string | null;
  /**
   * A tangent to open once its parent thread is on screen. `handedOff` marks
   * one whose surface is being navigated to: that surface may still be opening
   * its folder or review, so it waits for the thread instead of looking for
   * another owner.
   */
  requestedTangent: { parentId: string; tangentId: string; handedOff?: true } | null;
  inFlightGenerations: Map<string, string>;
  optimisticMessages: Map<string, OptimisticMessage>;
  /**
   * The in-flight retrieval trace per conversation. This is the live view of an
   * event stream, not backend state — it is replaced by the persisted trace in
   * the message metadata the moment the turn finishes.
   */
  liveRetrieval: Map<string, RetrievalTrace>;
  /**
   * What the in-flight turn has done so far, per conversation, oldest first.
   *
   * A tool round can run for minutes without emitting a single character, so
   * without this the UI has only a spinner and no way to tell work from a hang.
   * Start and finish events share a step id and are merged in place, so the
   * running step stays where it is instead of jumping to the end when it
   * finishes. Cleared when the turn ends, like `liveRetrieval`: from then on
   * the persisted `metadata.turn` is the record.
   */
  liveSteps: Map<string, TurnStep[]>;
  /**
   * The model the in-flight turn is pinned to, per conversation. Sent once,
   * as soon as the turn has it; cleared with `liveSteps`, after which the
   * persisted turn record names the model.
   */
  liveModel: Map<string, TurnModel>;
  /** Text the composer should adopt on its next render (deep links, retries). */
  composerDraft: string | null;
  error: string | null;
  /** Per-conversation action errors for scoped panes (Explorer/Review/Tutor/Tangent). */
  scopedErrors: Map<string, string>;
  requestedLinkedConversationIds: Set<string>;
  requestedWebSourceConversationIds: Set<string>;
  requestedMembershipDocumentIds: Set<string>;
}

export const useConversationUiStore = create<ConversationUiState>(() => ({
  selectedSpaceId: null,
  filterMode: 'all',
  searchQuery: '',
  activeConversationId: null,
  requestedTangent: null,
  inFlightGenerations: new Map(),
  optimisticMessages: new Map(),
  liveRetrieval: new Map(),
  liveSteps: new Map(),
  liveModel: new Map(),
  composerDraft: null,
  error: null,
  scopedErrors: new Map(),
  requestedLinkedConversationIds: new Set(),
  requestedWebSourceConversationIds: new Set(),
  requestedMembershipDocumentIds: new Set(),
}));

export const conversationUiStore = useConversationUiStore;
