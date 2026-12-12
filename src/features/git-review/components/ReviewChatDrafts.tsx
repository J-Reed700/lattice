import { useMemo } from 'react';

import { useAcceptDrafts, useDiscussions } from '../api/discussions';
import { describeDrafts, draftsFromChat } from '../model/drafts';

/**
 * One line above the composer while the model's drafts from this chat wait for
 * the reader. The drafts themselves are drawn in the columns, where they can
 * be read against the code; this only says they are there, and accepts them all.
 */
export function ReviewChatDrafts({ reviewId, conversationId }: { reviewId: string; conversationId: string }) {
  const discussions = useDiscussions(reviewId);
  const { mutate: accept, isPending } = useAcceptDrafts();
  const ids = useMemo(() => draftsFromChat(discussions.data ?? [], conversationId), [conversationId, discussions.data]);
  if (ids.length === 0) return null;

  return (
    <p
      role="status"
      className="flex items-center gap-2 border-t border-border-subtle px-6 py-1.5 text-xs tabular-nums text-text-muted"
    >
      <span className="min-w-0 truncate text-text-secondary">{describeDrafts(ids.length)}</span>
      <span aria-hidden="true">·</span>
      <button
        type="button"
        disabled={isPending}
        onClick={() => accept({ reviewId, commentIds: ids })}
        className="rounded-sm text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
      >
        Accept all
      </button>
    </p>
  );
}
