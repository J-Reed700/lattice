import { useEffect } from 'react';

import type * as Wire from '@/lib/bindings';

import { useLinkedReview } from './ForgeReviewContext';
import { SubmitReviewDialog } from './SubmitReviewDialog';
import { useForgePublishStore } from '../../stores/forgePublishStore';

/**
 * Opens the Submit review dialog when the toolbar's button or `⌘⇧↵` asks. A
 * review that can't publish (not linked, or its host is read-only) has no such
 * dialog: the ask is dropped, so it can't be waiting when the host is mended.
 */
export function SubmitReviewHost({ review }: { review: Wire.GitReviewDto }) {
  const open = useForgePublishStore((state) => state.submitOpen);
  const setOpen = useForgePublishStore((state) => state.setSubmitOpen);
  const linked = useLinkedReview();
  const writable = linked?.capabilities?.readOnly === false;
  // Until the change request has loaded nothing is known; an ask made then is kept.
  const known = linked !== null && linked.capabilities !== null;

  useEffect(() => {
    if (open && known && !writable) setOpen(false);
  }, [known, open, setOpen, writable]);

  // A review's dialog is closed with it.
  useEffect(() => () => setOpen(false), [review.id, setOpen]);

  return open && writable ? <SubmitReviewDialog review={review} onClose={() => setOpen(false)} /> : null;
}
