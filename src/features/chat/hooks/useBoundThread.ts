import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { Conversation } from '@/types/conversation';

import { useRenameConversation } from './useRenameConversation';
import { fetchConversationList } from '../api/conversationQueryData';
import { conversationUiStore } from '../stores/conversationUiStore';

export interface BoundThreads {
  /** Conversations bound to this scope, most recently updated first. */
  threads: Conversation[];
  activeId: string | null;
  /** True while threads are being fetched or the initial thread is being created. */
  preparing: boolean;
  error: string | null;
  select: (id: string) => void;
  /** Creates and binds a new thread, resolving its id or `null` on failure (with `error` set). */
  create: () => Promise<string | null>;
  rename: (id: string, title: string) => Promise<boolean>;
  remove: (id: string) => Promise<boolean>;
  retry: () => void;
  /**
   * Returns the active thread id, fetching or creating one if none exists yet.
   * Resolves `null` if no scope is active or creation fails.
   */
  ensureActive: () => Promise<string | null>;
}

export interface UseBoundThreadOptions {
  /** Scope identifier (e.g. folder root or review id), or `null` when disabled. */
  scopeKey: string | null;
  /** Stable React Query key under `conversationKeys.lists`. */
  queryKey: readonly unknown[];
  /** Filters the conversation list to threads belonging to this scope. */
  filter: (conversation: Conversation) => boolean;
  /** Prefix used when titling a newly created thread (`<prefix> · <timestamp>`). */
  titlePrefix: string;
  /** Automatically create a first thread when the scope has none. */
  autoCreate: boolean;
  /** Hold active-thread resolution and auto-creation until an external query settles. */
  waitingForDependency?: boolean;
  /** Remembered thread id to prefer over the newest thread when no explicit selection exists. */
  preferredId?: string | null;
  /** Binds the newly created conversation to the scope; throws on failure. */
  bind: (conversationId: string, scopeKey: string) => Promise<void>;
  /** Optimistic patch applied to `conversationKeys.detail(id)` immediately after binding. */
  patchDetail: (conversation: Conversation, scopeKey: string) => Conversation;
  /** Delete the newly created conversation if `bind` fails, avoiding orphans. */
  deleteOnBindFailure?: boolean;
  /** Called when a thread becomes active or is created/selected (e.g. persist lastThreadId). */
  onThreadActive?: (scopeKey: string, conversationId: string) => void;
}

const errorMessage = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

function datedThreadTitle(prefix: string): string {
  const stamp = new Date().toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  return `${prefix} · ${stamp}`;
}

/**
 * Shared thread-lifecycle hook for surfaces bound to a scope (Explorer folders,
 * Git reviews). Keeps the active thread in local state so visiting the surface
 * never overwrites `/chat`'s `activeConversationId`.
 */
export function useBoundThread({
  scopeKey,
  queryKey,
  filter,
  titlePrefix,
  autoCreate,
  waitingForDependency = false,
  preferredId = null,
  bind,
  patchDetail,
  deleteOnBindFailure = false,
  onThreadActive,
}: UseBoundThreadOptions): BoundThreads {
  const api = useApi();
  const queryClient = useQueryClient();
  const createConversation = useConversationsStore((state) => state.createConversation);
  const deleteConversation = useConversationsStore((state) => state.deleteConversation);
  const rename = useRenameConversation();
  const [selectedByScope, setSelectedByScope] = useState<Record<string, string | null>>({});
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** In-flight creation keyed by scope so concurrent callers share one new thread. */
  const creatingRef = useRef<{ scope: string; promise: Promise<string | null> } | null>(null);

  const threadsQuery = useQuery({
    queryKey,
    queryFn: async () => {
      const all = await fetchConversationList({ spaceId: null, filterMode: 'all', searchQuery: '' }, api);
      return all.filter(filter).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
    },
    enabled: Boolean(scopeKey),
    staleTime: 15_000,
  });

  const threads = useMemo(() => threadsQuery.data ?? [], [threadsQuery.data]);
  const explicitId = scopeKey ? (selectedByScope[scopeKey] ?? null) : null;
  const activeId = useMemo(() => {
    if (!scopeKey || !threadsQuery.isSuccess || waitingForDependency) return null;
    if (explicitId) {
      const picked = threads.find((thread) => thread.id === explicitId);
      if (picked) return picked.id;
    }
    if (preferredId) {
      const remembered = threads.find((thread) => thread.id === preferredId);
      if (remembered) return remembered.id;
    }
    return threads[0]?.id ?? null;
  }, [explicitId, preferredId, scopeKey, threads, threadsQuery.isSuccess, waitingForDependency]);

  const createThread = useCallback(
    async (targetScope: string): Promise<string | null> => {
      setCreating(true);
      setError(null);
      const previousActiveId = conversationUiStore.getState().activeConversationId;
      // Creating a conversation activates it in `/chat`; restore `/chat`'s selection.
      const keepChatSelection = () => {
        if (conversationUiStore.getState().activeConversationId !== previousActiveId) {
          conversationUiStore.setState({ activeConversationId: previousActiveId });
        }
      };
      let id: string | null = null;
      try {
        id = await createConversation(datedThreadTitle(titlePrefix), GENERAL_SPACE_ID);
        keepChatSelection();
        const made = id;
        await bind(made, targetScope);
        // The create response predates the binding; the send path reads it.
        queryClient.setQueryData<Conversation>(conversationKeys.detail(made), (current) =>
          current ? patchDetail(current, targetScope) : current,
        );
        // Seeded so the chat shows the thread before the list refetch lands.
        queryClient.setQueryData<Conversation[]>(queryKey, (current) => {
          const created = queryClient.getQueryData<Conversation>(conversationKeys.detail(made));
          return created ? [created, ...(current ?? []).filter((item) => item.id !== made)] : current;
        });
        setSelectedByScope((prev) => ({ ...prev, [targetScope]: made }));
        onThreadActive?.(targetScope, made);
        void queryClient.invalidateQueries({ queryKey: conversationKeys.detail(made) });
        await queryClient.invalidateQueries({ queryKey: conversationKeys.lists });
        return made;
      } catch (cause) {
        keepChatSelection();
        if (deleteOnBindFailure && id !== null) {
          await deleteConversation(id).catch(() => false);
          await queryClient.invalidateQueries({ queryKey: conversationKeys.lists });
        }
        setError(errorMessage(cause));
        return null;
      } finally {
        setCreating(false);
      }
    },
    [bind, createConversation, deleteConversation, deleteOnBindFailure, onThreadActive, patchDetail, queryClient, queryKey, titlePrefix],
  );

  const create = useCallback((): Promise<string | null> => {
    if (!scopeKey) return Promise.resolve(null);
    if (creatingRef.current?.scope === scopeKey) return creatingRef.current.promise;
    const promise = createThread(scopeKey).finally(() => {
      if (creatingRef.current?.promise === promise) creatingRef.current = null;
    });
    creatingRef.current = { scope: scopeKey, promise };
    return promise;
  }, [createThread, scopeKey]);

  useEffect(() => {
    if (!scopeKey || !threadsQuery.isSuccess || waitingForDependency || creating || error) return;
    if (activeId) {
      onThreadActive?.(scopeKey, activeId);
      return;
    }
    if (autoCreate) {
      void create();
    }
  }, [activeId, autoCreate, create, creating, error, onThreadActive, scopeKey, threadsQuery.isSuccess, waitingForDependency]);

  const select = useCallback(
    (id: string) => {
      if (!scopeKey) return;
      setSelectedByScope((prev) => ({ ...prev, [scopeKey]: id }));
      onThreadActive?.(scopeKey, id);
    },
    [onThreadActive, scopeKey],
  );

  const remove = useCallback(
    async (id: string) => {
      const removed = await deleteConversation(id);
      if (removed && scopeKey) {
        setSelectedByScope((prev) => (prev[scopeKey] === id ? { ...prev, [scopeKey]: null } : prev));
        await queryClient.invalidateQueries({ queryKey });
      }
      return removed;
    },
    [deleteConversation, queryClient, queryKey, scopeKey],
  );

  const { refetch } = threadsQuery;
  const ensureActive = useCallback(async (): Promise<string | null> => {
    if (!scopeKey) return null;
    if (activeId) return activeId;
    // The list may not have landed yet; making a thread before it has would duplicate one that exists.
    const loaded = threadsQuery.data ?? (await refetch()).data;
    const existing =
      (explicitId ? loaded?.find((thread) => thread.id === explicitId)?.id : undefined) ??
      (preferredId ? loaded?.find((thread) => thread.id === preferredId)?.id : undefined) ??
      loaded?.[0]?.id;
    if (existing) return existing;
    return create();
  }, [activeId, create, explicitId, preferredId, refetch, scopeKey, threadsQuery.data]);

  const retry = useCallback(() => {
    setError(null);
    void refetch();
  }, [refetch]);

  return {
    threads,
    activeId,
    preparing:
      Boolean(scopeKey) &&
      (threadsQuery.isPending || creating || (autoCreate && !activeId && !error && !threadsQuery.isError)),
    error: error ?? (threadsQuery.isError ? threadsQuery.error.message : null),
    select,
    create,
    rename,
    remove,
    retry,
    ensureActive,
  };
}
