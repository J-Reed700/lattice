import { createContext, createElement, useContext, useLayoutEffect, useRef, type ReactNode } from 'react';

import { useSyncExternalStoreWithSelector } from 'use-sync-external-store/with-selector';
import { createStore, type StoreApi } from 'zustand/vanilla';

import type { ConversationsState } from './conversationsStore.types';

export type { ConversationFilterMode } from './conversationsStore.types';

/**
 * The conversation session every surface reads: the conversations, the
 * selected space and the turn in flight. Chat's controller provides it at the
 * root (`ConversationsProvider`); Journal, Spaces and the others read it here
 * without importing Chat.
 */
type ConversationsSnapshot = StoreApi<ConversationsState>;
const ConversationsContext = createContext<ConversationsSnapshot | null>(null);

const ThreadStartContext = createContext<string | undefined>(undefined);

/** The message the open thread begins after, when its view keeps the earlier
 * ones out of sight. Its first message still follows that one. */
export function useThreadStartsAfter(): string | undefined {
  return useContext(ThreadStartContext);
}

/** A transcript can project the shared controller onto a different conversation
 * without selecting it globally or starting a second generation lifecycle. */
export function ConversationSnapshotProvider({
  value,
  threadStartsAfter,
  getLiveOverlay,
  subscribeLive,
  children,
}: {
  value: ConversationsState;
  /** The message this view's thread begins after, when it leaves earlier messages out of sight. */
  threadStartsAfter?: string;
  /** Optional fresh high-frequency slice merged into `value` on commit without re-rendering the provider. */
  getLiveOverlay?: () => Partial<ConversationsState>;
  /** Optional imperative subscription that pushes high-frequency slices directly into the store. */
  subscribeLive?: (_store: ConversationsSnapshot) => (() => void) | void;
  children?: ReactNode;
}) {
  const storeRef = useRef<ConversationsSnapshot | null>(null);
  if (!storeRef.current) {
    storeRef.current = createStore<ConversationsState>(() => (
      getLiveOverlay ? { ...value, ...getLiveOverlay() } : value
    ));
  }

  // Keep the context value stable. Consumers subscribe to the external store
  // with a selector, so a streaming text change only wakes consumers whose
  // selected value actually changed.
  useLayoutEffect(() => {
    storeRef.current?.setState(
      getLiveOverlay ? { ...value, ...getLiveOverlay() } : value,
      true,
    );
  }, [value, getLiveOverlay]);

  useLayoutEffect(() => {
    if (!subscribeLive || !storeRef.current) return;
    if (getLiveOverlay) {
      storeRef.current.setState(getLiveOverlay());
    }
    return subscribeLive(storeRef.current);
  }, [subscribeLive, getLiveOverlay]);

  return createElement(
    ConversationsContext.Provider,
    { value: storeRef.current },
    createElement(ThreadStartContext.Provider, { value: threadStartsAfter }, children),
  );
}

function useStore(): ConversationsSnapshot {
  const store = useContext(ConversationsContext);
  if (!store) throw new Error('useConversationsStore must be used within ConversationsProvider.');
  return store;
}

export function useConversationsStore<T>(
  selector: (_state: ConversationsState) => T
): T {
  const store = useStore();
  return useSyncExternalStoreWithSelector(
    store.subscribe,
    store.getState,
    store.getState,
    selector,
    Object.is
  );
}

const NOOP_SUBSCRIBE = () => () => {};
const GET_NULL = () => null;

export function useOptionalConversationsStore<T>(
  selector: (_state: ConversationsState) => T
): T | null {
  const store = useContext(ConversationsContext);
  const subscribe = store ? store.subscribe : NOOP_SUBSCRIBE;
  const getSnapshot = store ? store.getState : GET_NULL;
  return useSyncExternalStoreWithSelector(
    subscribe,
    getSnapshot,
    getSnapshot,
    (state) => (state ? selector(state) : null),
    Object.is
  );
}

