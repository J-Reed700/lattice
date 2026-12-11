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
 * It watches the conversation's saved messages in the cache, which the chat
 * keeps up to date as turns land, and never fetches. `onSent` runs once per
 * pending handoff.
 */
export function useHandoffTracker(pending: PendingHandoff | null, onSent: (pending: PendingHandoff) => void): void {
  const client = useQueryClient();
  const sent = useEffectEvent(onSent);

  useEffect(() => {
    if (!pending) return;
    const key = conversationKeys.messages(pending.conversationId);
    const hash = hashKey(key);
    let done = false;
    const check = () => {
      if (done) return;
      const messages = client.getQueryData<ConversationMessage[]>(key);
      if (messages && wasSent(pending, messages)) {
        done = true;
        sent(pending);
      }
    };
    check();
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type === 'updated' && event.query.queryHash === hash) check();
    });
    return unsubscribe;
  }, [client, pending]);
}
