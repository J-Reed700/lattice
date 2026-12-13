import { Send } from 'lucide-react';

import { Button } from '@/components/ui/button';

import { useLinkedReview } from './ForgeReviewContext';
import { useDiscussions } from '../../api/discussions';
import { shortcutFor } from '../../model/keymap';
import { queuedEntries } from '../../model/publish';
import { useForgePublishStore } from '../../stores/forgePublishStore';

/**
 * "Submit review (3)" in the toolbar (design §12.11): how many comments are
 * waiting to be published (those that failed last time, which a retry sends
 * again, included), and the way to the dialog that publishes them. It
 * is there for a linked review whose host can be written to, and for no other.
 */
export function SubmitReviewButton({ reviewId, className }: { reviewId: string; className?: string }) {
  const linked = useLinkedReview();
  const setOpen = useForgePublishStore((state) => state.setSubmitOpen);
  const writable = linked?.capabilities?.readOnly === false;
  const discussions = useDiscussions(reviewId, null, writable);
  if (!linked || !writable) return null;
  const waiting = queuedEntries(discussions.data ?? []).length;
  const key = shortcutFor('submitReview');
  return (
    <Button
      type="button"
      variant={waiting > 0 ? 'default' : 'outline'}
      size="sm"
      className={className}
      title={key ? `Publish your review (${key})` : 'Publish your review'}
      onClick={() => setOpen(true)}
    >
      <Send aria-hidden="true" />
      {waiting > 0 ? `Submit review (${waiting})` : 'Submit review'}
    </Button>
  );
}
