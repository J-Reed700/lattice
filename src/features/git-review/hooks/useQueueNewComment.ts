import type * as Wire from '@/lib/bindings';

import { useQueueForReview } from '../api/forgePublish';
import { useLinkedReview } from '../components/forge/ForgeReviewContext';

/**
 * What to do after a comment of the reader's is written: in a linked review
 * whose host can be written to, gather it into the review being built (design
 * §11.2, "Add to review"); anywhere else, nothing. A composer calls the
 * function it gets, if it gets one, with the discussion the backend answered.
 */
export function useQueueNewComment(reviewId: string): ((discussion: Wire.DiscussionDto) => Promise<void>) | null {
  const linked = useLinkedReview();
  const queue = useQueueForReview(reviewId);
  return linked?.capabilities?.readOnly === false ? queue : null;
}
