import { useLayoutEffect } from 'react';

import type { ConversationsSnapshot } from '@/shared/conversations/conversationsStore';

import { useConversationsController } from './useConversationsController';

interface ConversationsControllerBridgeProps {
  store: ConversationsSnapshot;
  onReady: () => void;
}

/**
 * Mounts the full conversation controller inside its own lazy chunk and pushes
 * every live snapshot into the root `ConversationsSnapshot` store.
 */
export function ConversationsControllerBridge({
  store,
  onReady,
}: ConversationsControllerBridgeProps) {
  const controller = useConversationsController();

  useLayoutEffect(() => {
    store.setState(controller, true);
    onReady();
  }, [controller, onReady, store]);

  return null;
}
