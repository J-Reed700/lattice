import { useState } from 'react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';
import { clearDraft, readDraft } from '@/shared/drafts/drafts';

import { useLinkedReview } from './ForgeReviewContext';
import { useAddComment } from '../../api/discussions';
import { useSetForgeResolved } from '../../api/forgePublish';
import { useQueueNewComment } from '../../hooks/useQueueNewComment';
import { isResolved } from '../../model/discussions';
import { CommentComposer } from '../CommentComposer';

/** Where unsent reply text waits: the same place a local discussion's reply does, so one draft is one draft. */
const draftKeyFor = (discussionId: string): string => `git-review:reply:${discussionId}`;

const LINK_BUTTON =
  'rounded-sm text-xs text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

interface ThreadActionProps {
  discussion: Wire.DiscussionDto;
  reviewId: string;
}

/** Resolve or Reopen for a thread on the code host: offered only where the host lets a review do it. */
export function ForgeThreadResolve({ discussion, reviewId }: ThreadActionProps) {
  const linked = useLinkedReview();
  const resolve = useSetForgeResolved();
  const capabilities = linked?.capabilities;
  if (!capabilities || capabilities.readOnly || !capabilities.resolveThreads) return null;
  const resolved = isResolved(discussion);
  return (
    <div className="flex flex-col items-end gap-0.5">
      <Button
        type="button"
        size="sm"
        variant="ghost"
        disabled={resolve.isPending}
        onClick={() => resolve.mutate({ reviewId, discussionId: discussion.id, resolved: !resolved })}
      >
        {resolved ? 'Reopen' : 'Resolve'}
      </Button>
      {resolve.error && (
        <span role="alert" className="max-w-64 break-words text-right text-xs text-danger-fg">
          {resolve.error.message}
        </span>
      )}
    </div>
  );
}

/**
 * Replying in a thread that lives on the code host (design §11.7). The reply
 * is yours, written here: it joins the review you are building and posts when
 * you submit it, or at once from its badge. Offered only where the host can be
 * written to.
 */
export function ForgeThreadReply({ discussion, reviewId }: ThreadActionProps) {
  const linked = useLinkedReview();
  const key = draftKeyFor(discussion.id);
  const [replying, setReplying] = useState(() => readDraft(key) !== '');
  const reply = useAddComment();
  const queue = useQueueNewComment(reviewId);
  if (!linked?.capabilities || linked.capabilities.readOnly) return null;

  if (!replying) {
    return (
      <button type="button" className={`${LINK_BUTTON} self-start`} onClick={() => setReplying(true)}>
        Reply
      </button>
    );
  }
  return (
    <div className="flex flex-col gap-1">
      <CommentComposer
        mode="reply"
        label="Reply"
        draftKey={key}
        quoted={discussion.quoted}
        submitting={reply.isPending}
        error={reply.error?.message ?? null}
        onSubmit={({ kind, body, suggestion }) =>
          reply.mutate(
            { reviewId, discussionId: discussion.id, kind, body, suggestion },
            {
              onSuccess: (updated) => {
                void queue?.(updated);
                clearDraft(key);
                setReplying(false);
              },
            },
          )
        }
        onCancel={() => {
          clearDraft(key);
          reply.reset();
          setReplying(false);
        }}
      />
      <p className="text-xs text-text-muted">
        Your reply joins your review and posts when you submit it. You can post it now from its badge.
      </p>
    </div>
  );
}
