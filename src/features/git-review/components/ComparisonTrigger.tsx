import { useState } from 'react';

import { ChevronDown, GitCompareArrows } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import type * as Wire from '@/lib/bindings';

import { ComparisonPicker } from './ComparisonPicker';
import { useRepository, useSetComparison } from '../api/queries';

/**
 * The review's name, which is also the button that changes what it compares.
 * A new comparison makes a new round of the same review; the backend resolves
 * it and, if it refuses, says why under the picker.
 */
export function ComparisonTrigger({ review }: { review: Wire.GitReviewDto }) {
  const [open, setOpen] = useState(false);
  const repository = useRepository(review.root);
  const { mutate, isPending, error, reset } = useSetComparison();
  // A change request is compared by its host, not picked from refs (a later step).
  const editable = review.root !== null && review.comparison.mode !== 'change_request';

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
          className="min-w-0 max-w-[360px]"
        >
          <GitCompareArrows aria-hidden="true" />
          <span className="truncate font-medium">{review.title}</span>
          <ChevronDown aria-hidden="true" className="text-text-muted" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="start" aria-label="What to compare" className="w-[420px]">
        {repository.data && (
          <ComparisonPicker
            repository={repository.data}
            value={review.comparison}
            submitLabel="Compare"
            pending={isPending}
            error={error?.message ?? null}
            onApply={(comparison) => mutate({ reviewId: review.id, comparison }, { onSuccess: () => setOpen(false) })}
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
