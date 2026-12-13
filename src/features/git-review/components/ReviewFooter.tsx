import { Check, MessageSquarePlus } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useLinkedReview } from './forge/ForgeReviewContext';
import { SubmitReviewButton } from './forge/SubmitReviewButton';
import { ZoomControls, type ZoomControlsProps } from './ZoomControls';
import { useDiscussions } from '../api/discussions';
import { useReviewChatActions } from '../hooks/useReviewChatActions';
import { plural } from '../model/format';
import { UNSENT_COMMENTS } from '../model/handoff';
import { describeProgress, reviewProgress } from '../model/progress';
import { queuedEntries } from '../model/publish';

export interface ReviewFooterProps extends Pick<ZoomControlsProps, 'zoom' | 'onZoom' | 'codePx' | 'onCodeSize'> {
  review: Wire.GitReviewDto;
  /** The files the columns show. */
  files: readonly Wire.FileChangeDto[];
}

/**
 * The slim line under the columns that is always there (design §12.12): how
 * many files are viewed, how many comments are waiting, and the way to finish:
 * to publish them as a review, or to send them to the chat. It is also where the
 * reader zooms and sizes the code, since those are about the whole change and
 * the toolbar above may be folded away. Everything it shows is read from what
 * the page already has.
 */
export function ReviewFooter({ review, files, zoom, onZoom, codePx, onCodeSize }: ReviewFooterProps) {
  const chat = useReviewChatActions();
  const linked = useLinkedReview();
  const publishing = linked?.capabilities?.readOnly === false;
  const discussions = useDiscussions(review.id, null, publishing);
  const progress = reviewProgress(files);
  // Waiting to be published in a linked review (what the next submit sends), to be sent to the chat in any other.
  const waiting = publishing ? queuedEntries(discussions.data ?? []).length : review.unsentComments;

  return (
    <footer aria-label="Review progress" className="review-footer">
      <div
        role="progressbar"
        aria-label="Files viewed"
        aria-valuemin={0}
        aria-valuemax={progress.total}
        aria-valuenow={progress.viewed}
        aria-valuetext={describeProgress(progress)}
        className="review-footer__progress"
      >
        <span className={cn('review-footer__fill', progress.complete && 'review-footer__fill--done')} style={{ transform: `scaleX(${progress.fraction})` }} />
      </div>
      <div className="flex min-w-0 flex-1 items-center gap-3 overflow-hidden">
        <p className={cn('review-footer__text min-w-0 truncate', progress.complete && 'text-success-fg')}>
          {progress.complete && <Check aria-hidden="true" className="h-3.5 w-3.5 shrink-0" strokeWidth={2.25} />}
          <span className="truncate">
            {describeProgress(progress)}
            {progress.changedSince > 0 && <span className="text-warning-fg"> · {progress.changedSince} changed since viewed</span>}
          </span>
        </p>
        {waiting > 0 && <p className="review-footer__text shrink-0">{plural(waiting, 'comment', 'comments')} waiting</p>}
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {!publishing && chat && review.unsentComments > 0 && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-6 rounded-md px-2 text-xs"
            disabled={chat.busy}
            onClick={() => void chat.sendToChat(UNSENT_COMMENTS)}
          >
            <MessageSquarePlus aria-hidden="true" />
            Send {plural(review.unsentComments, 'comment', 'comments')} to chat
          </Button>
        )}
        <SubmitReviewButton reviewId={review.id} className="h-6 rounded-md px-2 text-xs" />
        <ZoomControls zoom={zoom} onZoom={onZoom} codePx={codePx} onCodeSize={onCodeSize} className="shrink-0" />
      </div>
    </footer>
  );
}
