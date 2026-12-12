import { ExternalLink, TriangleAlert } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useLinkedReview } from './ForgeReviewContext';
import { HostLink } from './HostLink';
import { useCommentNow, useSetPublishMode } from '../../api/forgePublish';
import { canBeOnFile, describePublishState } from '../../model/publish';

const ACTION =
  'rounded-sm underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50';

export interface PublishBadgeProps {
  reviewId: string;
  /** The discussion the comment is in: whether it can be posted on its file depends on where it stands in it. */
  discussion: Wire.DiscussionDto;
  comment: Wire.CommentDto;
}

/**
 * Where a comment of yours stands with the code host (design §11.7, §12.11):
 * only in Lattice, gathered into the review you are building, published, or
 * failed with the host's reason and a way to try again. It sits on every
 * comment you wrote in a linked review, and on none anywhere else, and on
 * none at all when the host can't be written to.
 */
export function PublishBadge({ reviewId, discussion, comment }: PublishBadgeProps) {
  const linked = useLinkedReview();
  const setMode = useSetPublishMode();
  const now = useCommentNow();
  const writable = linked?.capabilities?.readOnly === false;
  // Yours, whoever wrote it first: a draft of the model's that you accepted is published like any other. Only what the
  // host wrote, and a draft you haven't accepted, has no badge.
  if (!linked || !writable || comment.author === 'forge' || comment.status !== 'posted') return null;

  const { labels } = linked;
  const busy = setMode.isPending || now.isPending;
  const error = now.error ?? setMode.error;
  const state = comment.publishState;
  const gather = (mode: 'local' | 'pending') => setMode.mutate({ reviewId, commentIds: [comment.id], mode });
  const post = () => now.mutate({ reviewId, commentId: comment.id });
  // Where the host refused a comment for its lines, it can still be said about the file.
  const postOnFile = () => now.mutate({ reviewId, commentId: comment.id, asFile: true });

  return (
    <div
      data-publish-state={state}
      className={cn('flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs', state === 'failed' ? 'text-danger-fg' : 'text-text-muted')}
    >
      {state === 'failed' && <TriangleAlert aria-hidden="true" className="h-3 w-3 shrink-0" />}
      <span className="font-medium">{describePublishState(state)}</span>
      {state === 'failed' && comment.publishError && <span className="min-w-0 break-words">{comment.publishError}</span>}
      {state === 'published' && comment.forgeUrl && (
        <HostLink
          href={comment.forgeUrl}
          aria-label={`Open the comment on ${labels.host}`}
          className={cn(ACTION, 'inline-flex items-center gap-1')}
        >
          on {labels.host}
          <ExternalLink aria-hidden="true" className="h-3 w-3" />
        </HostLink>
      )}
      {state === 'local' && (
        <button type="button" className={ACTION} disabled={busy} onClick={() => gather('pending')}>
          Add to review
        </button>
      )}
      {(state === 'local' || state === 'pending') && (
        <button type="button" className={ACTION} disabled={busy} onClick={post}>
          Comment now
        </button>
      )}
      {state === 'pending' && (
        <button type="button" className={ACTION} disabled={busy} onClick={() => gather('local')}>
          Keep local
        </button>
      )}
      {state === 'failed' && (
        <>
          <button type="button" className={ACTION} disabled={busy} onClick={post}>
            Retry
          </button>
          {linked.capabilities?.fileComments && canBeOnFile({ discussion, comment }) && (
            <button type="button" className={ACTION} disabled={busy} onClick={postOnFile}>
              Post as file comment
            </button>
          )}
          {/* A comment that failed is in the next review already, and goes again with it: what is left to choose is to take it out. */}
          <button type="button" className={ACTION} disabled={busy} onClick={() => gather('local')}>
            Keep local
          </button>
        </>
      )}
      {error && (
        <span role="alert" className="w-full text-danger-fg">
          {error.message}
        </span>
      )}
    </div>
  );
}
