import { useCallback } from 'react';

import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';

import { useCreateReview } from '../api/queries';
import { reviewPath } from '../model/paths';

/**
 * Creates a review of `root` and opens it. A comparison the backend refuses
 * ("Pick a branch other than main") rejects with its message, for the caller
 * to show where the person asked.
 */
export function useStartReview() {
  const { mutateAsync, isPending } = useCreateReview();
  const navigate = useAppNavigate();
  const start = useCallback(
    async (root: string, comparison: Wire.ComparisonSpecDto): Promise<void> => {
      const review = await mutateAsync({ root, comparison });
      navigate(reviewPath(review.id));
    },
    [mutateAsync, navigate],
  );
  return { start, starting: isPending };
}
