import { useState } from 'react';

import { EmptyState } from '@/components/EmptyState';
import { Button } from '@/components/ui/button';

import { DeleteReviewDialog } from './ReviewDialogs';
import { useReviews } from '../api/queries';
import { useDeleteReviewAction } from '../hooks/useDeleteReviewAction';

export interface ReviewUnavailableProps {
  reviewId: string;
  /** The backend's words for why it could not be read. */
  message: string;
  /** Leaves the page, for the start screen. */
  onLeave: () => void;
}

/**
 * A review the backend could not read. The one thing that is still wanted of
 * it is to be got rid of, so that is offered beside going back: a review that
 * can't be opened has no menu to delete it from.
 */
export function ReviewUnavailable({ reviewId, message, onLeave }: ReviewUnavailableProps) {
  const reviews = useReviews(null);
  const [confirming, setConfirming] = useState(false);
  const remove = useDeleteReviewAction(reviewId, onLeave);
  const title = reviews.data?.find((review) => review.id === reviewId)?.title ?? null;

  return (
    <div className="flex h-full flex-col items-center justify-center">
      <EmptyState
        title="This review couldn't be opened"
        description={message}
        action={{ label: 'Back to reviews', onClick: onLeave }}
        className="pb-4"
      />
      <Button type="button" variant="ghost" size="sm" className="text-danger-fg" onClick={() => setConfirming(true)}>
        Delete review…
      </Button>
      {confirming && <DeleteReviewDialog title={title} onDelete={remove} onCancel={() => setConfirming(false)} />}
    </div>
  );
}
