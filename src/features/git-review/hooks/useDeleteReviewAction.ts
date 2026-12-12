import { useCallback } from 'react';

import { toast } from '@/stores/toastStore';

import { useDeleteReview } from '../api/queries';

/**
 * Deleting a review, as the confirm dialog asks for it: it resolves `true`
 * once the review is gone (after `onDeleted` has run), and `false` once the
 * refusal has been said, so the dialog stays open on it.
 */
export function useDeleteReviewAction(reviewId: string, onDeleted: () => void) {
  const { mutateAsync } = useDeleteReview();
  return useCallback(
    async (withConversations: boolean): Promise<boolean> => {
      try {
        await mutateAsync({ reviewId, withConversations });
        onDeleted();
        return true;
      } catch (error) {
        toast.error("Couldn't delete the review", { message: error instanceof Error ? error.message : String(error) });
        return false;
      }
    },
    [mutateAsync, onDeleted, reviewId],
  );
}
