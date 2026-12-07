import { useEffect, useEffectEvent, useRef } from 'react';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';

/** The replies under way: each writing conversation's id, with the request id of its turn. */
type Writing = ReadonlyMap<string, string>;

const NONE_WRITING: Writing = new Map();

/**
 * The conversations of `before` whose turn has ended by `after`: each is no
 * longer writing, or is writing another turn. A turn ends once, however it ends.
 */
export function endedTurns(before: Writing, after: Writing): string[] {
  return [...before].filter(([id, requestId]) => after.get(id) !== requestId).map(([id]) => id);
}

/**
 * Calls `listener` with the conversation of every turn that ends from now on,
 * in any conversation, whatever is on screen. Returns the call that stops it.
 */
export function listenForTurnEnds(listener: (conversationId: string) => void): () => void {
  return conversationUiStore.subscribe((state, previous) => {
    if (state.inFlightGenerations === previous.inFlightGenerations) return;
    for (const id of endedTurns(previous.inFlightGenerations, state.inFlightGenerations)) listener(id);
  });
}

/**
 * Calls the newest `onEnd` once with the id of each conversation in
 * `conversationIds` whose turn ends. A conversation that was never writing,
 * and one that joins or leaves `conversationIds`, calls nothing.
 */
export function useTurnEnds(conversationIds: readonly string[], onEnd: (conversationId: string) => void): void {
  const inFlight = useConversationsStore((state) => state.inFlightGenerations);
  const watched = useRef(NONE_WRITING);
  const notify = useEffectEvent((conversationId: string) => onEnd(conversationId));

  useEffect(() => {
    const listed = new Set(conversationIds);
    for (const id of endedTurns(watched.current, inFlight)) {
      if (listed.has(id)) notify(id);
    }
    watched.current = new Map([...inFlight].filter(([id]) => listed.has(id)));
  }, [conversationIds, inFlight]);
}
