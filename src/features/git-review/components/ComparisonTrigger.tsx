import { useState } from 'react';

import { ChevronDown, GitCompareArrows } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import type * as Wire from '@/lib/bindings';

import { ComparisonPicker } from './ComparisonPicker';
import { useRepository, useSetComparison } from '../api/queries';
import { useConfirmUnsavedEdits } from '../hooks/useConfirmUnsavedEdits';

import type { Comparison } from '../model/comparison';

/**
 * The review's name, which is also the button that changes what it compares.
 * A new comparison makes a new round of the same review; the backend resolves
 * it and, if it refuses, says why under the picker.
 */
export function ComparisonTrigger({ review }: { review: Wire.GitReviewDto }) {
  const [open, setOpen] = useState(false);
  const repository = useRepository(review.root);
  const { mutate, isPending, error, reset } = useSetComparison();
  const confirmEdits = useConfirmUnsavedEdits(review.root);
  /** The unsaved work is being asked about. */
  const [asking, setAsking] = useState(false);
  // A change request is compared by its host, not picked from refs (a later step).
  const editable = review.root !== null && review.comparison.mode !== 'change_request';

  // A new round may leave Edit, or have no column for a file being typed in: what is unsaved is asked about first.
  const apply = async (comparison: Comparison) => {
    setAsking(true);
    try {
      if (!(await confirmEdits())) return;
    } finally {
      setAsking(false);
    }
    // The question may have closed the picker, which is where a refusal is said.
    mutate({ reviewId: review.id, comparison }, { onSuccess: () => setOpen(false), onError: () => setOpen(true) });
  };

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) reset();
      }}
    >
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={!editable}
          aria-label={`${review.title}. Change what is compared`}
          title={review.title}
          className="min-w-0 max-w-[240px] shrink px-2 @6xl:max-w-[340px]"
        >
          <GitCompareArrows aria-hidden="true" />
          <span className="truncate font-medium">{review.title}</span>
          <ChevronDown aria-hidden="true" className="text-text-muted" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="start" aria-label="What to compare" className="w-[min(32rem,calc(100vw-2rem))]">
        {repository.data && (
          <ComparisonPicker
            repository={repository.data}
            value={review.comparison}
            submitLabel="Compare"
            pending={isPending || asking}
            error={error?.message ?? null}
            onApply={(comparison) => void apply(comparison)}
          />
        )}
        {repository.isError && (
          <p role="alert" className="text-xs text-danger-fg">
            {repository.error.message}
          </p>
        )}
        {repository.isPending && <p className="text-xs text-text-muted">Loading…</p>}
      </PopoverContent>
    </Popover>
  );
}
