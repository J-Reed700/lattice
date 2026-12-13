import { useCallback, useMemo } from 'react';

import { useApi } from '@/contexts/ApiContext';
import { useBoundThread, type BoundThreads } from '@/features/chat';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { Conversation } from '@/types/conversation';

import { useBindReviewConversation } from '../api/chat';

/** Under the list prefix, so every list invalidation refreshes it too. */
const threadsKey = (reviewId: string) => [...conversationKeys.lists, 'review', reviewId] as const;

export type ReviewThreads = BoundThreads;

export interface UseReviewThreadOptions {
  reviewId: string;
  /** The repository's folder; a review without one is bound to the review alone. */
  root: string | null;
  /** The review's name, which titles its threads. */
  title: string | null;
  /** Start a first thread when there is none. Off while the chat is collapsed, so a closed column makes nothing. */
  autoCreate: boolean;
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
  const { mutateAsync: bindReview } = useBindReviewConversation();

  const queryKey = useMemo(() => threadsKey(reviewId), [reviewId]);
  const filter = useCallback((conversation: Conversation) => conversation.reviewId === reviewId, [reviewId]);
  const bind = useCallback(
    async (conversationId: string, targetReviewId: string) => {
      if (root !== null) {
        const folder = await api.setConversationExplorerRoot(conversationId, root);
        if (!folder.ok) throw new Error(folder.error);
      }
      try {
        await bindReview({ conversationId, reviewId: targetReviewId });
      } catch {
        // Once more: a refused bind is more often a hiccup than a verdict.
        await bindReview({ conversationId, reviewId: targetReviewId });
      }
    },
    [api, bindReview, root],
  );
  const patchDetail = useCallback(
    (conversation: Conversation, targetReviewId: string): Conversation => ({
      ...conversation,
      explorerRoot: root,
      reviewId: targetReviewId,
    }),
    [root],
  );

  return useBoundThread({
    scopeKey: reviewId,
    queryKey,
    filter,
    titlePrefix: title?.trim() || 'Review',
    autoCreate,
    bind,
    patchDetail,
    deleteOnBindFailure: true,
  });
}
