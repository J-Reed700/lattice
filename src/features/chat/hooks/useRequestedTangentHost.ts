import { useEffect, useRef } from 'react';

import { useApi } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { surfaceHref } from '@/shared/surfaces';
import { toast } from '@/stores/toastStore';

export interface RequestedTangentHostThreads {
  threads?: ReadonlyArray<{ id: string }>;
  activeId?: string | null;
  preparing?: boolean;
  select?: (id: string) => void;
}

const EMPTY_THREADS: ReadonlyArray<{ id: string }> = [];

/**
 * Coordinates `conversationUiStore.requestedTangent` for surfaces that host
 * their own bound chat threads (Explorer and Git Review).
 *
 * - If the tangent's parent belongs to this surface's threads, opens the chat
 *   drawer (when applicable) and selects the parent thread while leaving
 *   `requestedTangent` set so the newly mounted `ConversationTangents` consumes
 *   and clears it without racing.
 * - If the thread list has finished loading and the parent belongs to another
 *   surface (e.g. a Review tangent viewed in Explorer on the same file), clears
 *   `requestedTangent` immediately so it never leaks cross-surface and offers a
 *   one-click jump to its owning surface.
 */
export function useRequestedTangentHost({
  threads,
  onOpenChat,
}: {
  threads: RequestedTangentHostThreads;
  onOpenChat?: () => void;
}): void {
  const api = useApi();
  const navigate = useAppNavigate();
  const requestedTangent = conversationUiStore((state) => state.requestedTangent);
  const threadList = threads.threads ?? EMPTY_THREADS;
  const activeId = threads.activeId ?? null;
  const preparing = Boolean(threads.preparing);
  const select = threads.select;
  const mountedRef = useRef(true);
  const lookupSeqRef = useRef(0);
  const handedOffTargetRef = useRef<{ parentId: string; tangentId: string } | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!requestedTangent) {
      handedOffTargetRef.current = null;
      return;
    }
    if (preparing) {
      handedOffTargetRef.current = null;
      return;
    }

    const belongsHere = threadList.some((thread) => thread.id === requestedTangent.parentId);
    if (belongsHere) {
      handedOffTargetRef.current = null;
      onOpenChat?.();
      if (activeId !== requestedTangent.parentId) {
        select?.(requestedTangent.parentId);
      }
      return;
    }

    if (handedOffTargetRef.current === requestedTangent) {
      return;
    }
    handedOffTargetRef.current = null;

    const target = requestedTangent;
    const seq = ++lookupSeqRef.current;
    conversationUiStore.setState({ requestedTangent: null });

    const handoff = (href: string) => {
      const nextTarget = { ...target };
      handedOffTargetRef.current = nextTarget;
      conversationUiStore.setState({ requestedTangent: nextTarget });
      navigate(href);
    };

    if (typeof api.getConversation !== 'function') return;
    void (async () => {
      try {
        const result = await api.getConversation(target.parentId);
        if (!mountedRef.current || lookupSeqRef.current !== seq || !result?.ok || !result.data?.conversation) {
          return;
        }
        const detail = result.data.conversation;
        if (detail.reviewId) {
          const reviewId = detail.reviewId;
          toast.info('This tangent belongs to another review', {
            action: {
              label: 'Open review',
              onClick: () => handoff(`/review?review=${encodeURIComponent(reviewId)}`),
            },
          });
        } else if (detail.explorerRoot) {
          const explorerRoot = detail.explorerRoot;
          toast.info('This tangent belongs to an Explorer folder', {
            action: {
              label: 'Open in Explorer',
              onClick: () => handoff(surfaceHref('explorer', { root: explorerRoot })),
            },
          });
        } else {
          toast.info('This tangent belongs to a Chat conversation', {
            action: {
              label: 'Open in Chat',
              onClick: () => handoff(`/chat?conversationId=${encodeURIComponent(detail.id)}`),
            },
          });
        }
      } catch {
        // Cross-surface lookup is best-effort; requestedTangent is already cleared.
      }
    })();
  }, [activeId, api, navigate, onOpenChat, preparing, requestedTangent, select, threadList]);
}
