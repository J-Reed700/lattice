import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { fetchConversationList } from '@/features/chat/api/conversationQueryData';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { Conversation } from '@/types/conversation';

import { useBindReviewConversation } from '../api/chat';

/** Under the list prefix, so every list invalidation refreshes it too. */
const threadsKey = (reviewId: string) => [...conversationKeys.lists, 'review', reviewId] as const;

export interface ReviewThreads {
  /** The review's conversations, the one written to last first. */
  threads: Conversation[];
  activeId: string | null;
  /** True while the review's threads are being found, or the first one made. */
  preparing: boolean;
  error: string | null;
  select: (id: string) => void;
  /** Makes a thread and resolves with its id, or `null` once the failure is in `error`. */
  create: () => Promise<string | null>;
  remove: (id: string) => Promise<boolean>;
  retry: () => void;
  /**
   * The thread the next message goes to: the one shown, else the newest, and
   * a new one when the review has none. Resolves `null` if none could be made.
   */
  ensureActive: () => Promise<string | null>;
}

export interface UseReviewThreadOptions {
  reviewId: string;
  /** The repository's folder; a review without one is bound to the review alone. */
  root: string | null;
  /** The review's name, which titles its threads. */
  title: string | null;
  /** Start a first thread when there is none. Off while the chat is collapsed, so a closed column makes nothing. */
  autoCreate: boolean;
}

const message = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

function threadTitle(reviewTitle: string | null): string {
  const stamp = new Date().toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  return `${reviewTitle?.trim() || 'Review'} · ${stamp}`;
}

/**
 * The conversations bound to a review, and which of them the chat shows
 * (design §10.1). Modelled on `useExplorerThread`: the thread shown is local
 * state projected into `<ChatPanel />` through `ScopedConversationProvider`,
 * so opening a review never moves `/chat`'s selection.
 *
 * A new thread is made in three ordered calls: the conversation, its folder
 * (as Explorer binds it, which files it in the folder's space), then the
 * review. A conversation that cannot be bound to its review is deleted, not
 * left behind as a folder thread that no review shows.
 */
export function useReviewThread({ reviewId, root, title, autoCreate }: UseReviewThreadOptions): ReviewThreads {
  const api = useApi();
  const queryClient = useQueryClient();
  const createConversation = useConversationsStore((state) => state.createConversation);
  const deleteConversation = useConversationsStore((state) => state.deleteConversation);
  const { mutateAsync: bindReview } = useBindReviewConversation();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The creation in flight, so two callers (the first-thread effect and a send) share one thread. */
  const creatingRef = useRef<Promise<string | null> | null>(null);

  const threadsQuery = useQuery({
    queryKey: threadsKey(reviewId),
    queryFn: async () => {
      const all = await fetchConversationList({ spaceId: null, filterMode: 'all', searchQuery: '' }, api);
      return all
        .filter((conversation) => conversation.reviewId === reviewId)
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
    },
    staleTime: 15_000,
  });
  const threads = useMemo(() => threadsQuery.data ?? [], [threadsQuery.data]);
  const activeId = useMemo(() => {
    if (!threadsQuery.isSuccess) return null;
    return threads.find((thread) => thread.id === selectedId)?.id ?? threads[0]?.id ?? null;
  }, [selectedId, threads, threadsQuery.isSuccess]);

  const createThread = useCallback(async (): Promise<string | null> => {
    setCreating(true);
    setError(null);
    const previousActiveId = conversationUiStore.getState().activeConversationId;
    // Making a conversation opens it in `/chat`; the review's thread is not that selection.
    const keepChatSelection = () => {
      if (conversationUiStore.getState().activeConversationId !== previousActiveId) {
        conversationUiStore.setState({ activeConversationId: previousActiveId });
      }
    };
    let id: string | null = null;
    try {
      // Made in General, never the Chat sidebar's space: binding it to the
      // folder files it in the folder's own space.
      id = await createConversation(threadTitle(title), GENERAL_SPACE_ID);
      keepChatSelection();
      const made = id;
      if (root !== null) {
        const folder = await api.setConversationExplorerRoot(made, root);
        if (!folder.ok) throw new Error(folder.error);
      }
      try {
        await bindReview({ conversationId: made, reviewId });
      } catch {
        // Once more: a refused bind is more often a hiccup than a verdict.
        await bindReview({ conversationId: made, reviewId });
      }
      // The create response predates the bindings; the send path reads them.
      queryClient.setQueryData<Conversation>(conversationKeys.detail(made), (current) =>
        current ? { ...current, explorerRoot: root, reviewId } : current);
      // Seeded so the chat shows the thread before the list is read again.
      queryClient.setQueryData<Conversation[]>(threadsKey(reviewId), (current) => {
        const created = queryClient.getQueryData<Conversation>(conversationKeys.detail(made));
        return created ? [created, ...(current ?? []).filter((item) => item.id !== made)] : current;
      });
      setSelectedId(made);
      void queryClient.invalidateQueries({ queryKey: conversationKeys.detail(made) });
      await queryClient.invalidateQueries({ queryKey: conversationKeys.lists });
      return made;
    } catch (cause) {
      keepChatSelection();
      if (id !== null) {
        // Never bound to the review: delete it rather than leave an orphan thread in the folder.
        await deleteConversation(id).catch(() => false);
        await queryClient.invalidateQueries({ queryKey: conversationKeys.lists });
      }
      setError(message(cause));
      return null;
    } finally {
      setCreating(false);
    }
  }, [api, bindReview, createConversation, deleteConversation, queryClient, reviewId, root, title]);

  const create = useCallback((): Promise<string | null> => {
    creatingRef.current ??= createThread().finally(() => {
      creatingRef.current = null;
    });
    return creatingRef.current;
  }, [createThread]);

  // A review opened with its chat showing and no thread starts one.
  useEffect(() => {
    if (!autoCreate || !threadsQuery.isSuccess || activeId || creating || error) return;
    void create();
  }, [activeId, autoCreate, create, creating, error, threadsQuery.isSuccess]);

  const select = useCallback((id: string) => setSelectedId(id), []);

  const remove = useCallback(
    async (id: string) => {
      const removed = await deleteConversation(id);
      if (removed) {
        setSelectedId((current) => (current === id ? null : current));
        await queryClient.invalidateQueries({ queryKey: threadsKey(reviewId) });
      }
      return removed;
    },
    [deleteConversation, queryClient, reviewId],
  );

  const { refetch } = threadsQuery;
  const ensureActive = useCallback(async (): Promise<string | null> => {
    if (activeId) return activeId;
    // The list may not have landed yet; making a thread before it has would duplicate one that exists.
    const loaded = threadsQuery.data ?? (await refetch()).data;
    const existing = loaded?.find((thread) => thread.id === selectedId)?.id ?? loaded?.[0]?.id;
    if (existing) return existing;
    return create();
  }, [activeId, create, refetch, selectedId, threadsQuery.data]);

  return {
    threads,
    activeId,
    preparing: threadsQuery.isPending || creating || (autoCreate && !activeId && !error && !threadsQuery.isError),
    error: error ?? (threadsQuery.isError ? threadsQuery.error.message : null),
    select,
    create,
    remove,
    retry: () => {
      setError(null);
      void refetch();
    },
    ensureActive,
  };
}
