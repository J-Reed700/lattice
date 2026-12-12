import { useEffect, useEffectEvent } from 'react';

import { hashKey, useQueryClient } from '@tanstack/react-query';

import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { ConversationMessage } from '@/types/conversation';

import { wasSent, type PendingHandoff } from '../model/handoff';

/**
 * Says when a handoff that sits in a composer has gone. The comments are marked
 * sent only then, not when the text is placed: a reader who clears the
 * composer, or whose message fails, has sent nothing.
 *
 * It watches the saved messages of every conversation a handoff waits in, in
 * the cache, which the chat keeps up to date as turns land, and never
 * fetches. `onSent` runs once per pending handoff, each for its own comments.
 */
export function useHandoffTracker(pending: readonly PendingHandoff[], onSent: (pending: PendingHandoff) => void): void {
  const client = useQueryClient();
  const sent = useEffectEvent(onSent);

  useEffect(() => {
    if (pending.length === 0) return;
    const hashes = new Set(pending.map((item) => hashKey(conversationKeys.messages(item.conversationId))));
    const done = new Set<PendingHandoff>();
    const check = () => {
      for (const item of pending) {
        if (done.has(item)) continue;
        const messages = client.getQueryData<ConversationMessage[]>(conversationKeys.messages(item.conversationId));
        if (messages && wasSent(item, messages)) {
          done.add(item);
          sent(item);
        }
      }
    };
    check();
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type === 'updated' && hashes.has(event.query.queryHash)) check();
    });
    return unsubscribe;
  }, [client, pending]);
}
