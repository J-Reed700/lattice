import { createElement, useCallback, type ReactNode } from 'react';

import { useQueryClient } from '@tanstack/react-query';

import { reconcilePersistedMessages } from '@/features/chat/controller/optimisticMessages';
import { useConversationsController } from '@/features/chat/controller/useConversationsController';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { ConversationSnapshotProvider } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';
import type { ConversationMessage } from '@/types/conversation';

import type { StoreApi } from 'zustand/vanilla';

function readLiveOverlay(queryClient: ReturnType<typeof useQueryClient>): Partial<ConversationsState> {
  const ui = conversationUiStore.getState();
  const persisted = ui.activeConversationId
    ? queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(ui.activeConversationId))
    : undefined;
  const optimisticMessages = ui.activeConversationId && persisted
    ? reconcilePersistedMessages(ui.optimisticMessages, ui.activeConversationId, persisted)
    : ui.optimisticMessages;
  return {
    optimisticMessages,
    liveRetrieval: ui.liveRetrieval,
    liveSteps: ui.liveSteps,
    liveModel: ui.liveModel,
  };
}

export function ConversationsProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  const controller = useConversationsController();
  const getLiveOverlay = useCallback(() => readLiveOverlay(queryClient), [queryClient]);
  const subscribeLive = useCallback((store: StoreApi<ConversationsState>) => (
    conversationUiStore.subscribe((next, prev) => {
      if (
        next.optimisticMessages === prev.optimisticMessages &&
        next.liveRetrieval === prev.liveRetrieval &&
        next.liveSteps === prev.liveSteps &&
        next.liveModel === prev.liveModel
      ) {
        return;
      }
      store.setState(readLiveOverlay(queryClient));
    })
  ), [queryClient]);
  return createElement(
    ConversationSnapshotProvider,
    { value: controller, getLiveOverlay, subscribeLive },
    children,
  );
}
