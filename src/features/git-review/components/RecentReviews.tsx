import { useState } from 'react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { baseName } from '../model/comparison';
import { lineStats, plural, whenAgo } from '../model/format';

/** Reviews listed before the rest are asked for. */
const SHOWN_AT_FIRST = 10;

export interface RecentReviewsProps {
  reviews: readonly Wire.GitReviewSummaryDto[];
  onOpen: (reviewId: string) => void;
}

/** What a review holds, in one line: its size, and the discussions still open. */
function describeReview(review: Wire.GitReviewSummaryDto): string {
  const parts = [`${lineStats(review.added, review.removed, review.statsComplete)} · ${plural(review.filesChanged, 'file', 'files')}`];
  if (review.openDiscussions > 0) parts.push(plural(review.openDiscussions, 'open discussion', 'open discussions'));
  return parts.join(' · ');
}

/** The reviews already made, most recently updated first, with their state and size. */
export function RecentReviews({ reviews, onOpen }: RecentReviewsProps) {
  const [all, setAll] = useState(false);
  const shown = all ? reviews : reviews.slice(0, SHOWN_AT_FIRST);

  return (
    <>
      <ul className="border-t border-border-subtle">
        {shown.map((review) => (
          <li key={review.id} className="border-b border-border-subtle">
            <button
              type="button"
              onClick={() => onOpen(review.id)}
              className="flex w-full flex-wrap items-center gap-x-4 gap-y-1 rounded-sm px-1 py-3 text-left transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.04)] focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
            >
              <span className="min-w-0 flex-1 basis-56">
                <span className="block truncate text-ui font-medium text-text-primary">{review.title}</span>
                <span className="mt-0.5 block truncate text-xs text-text-muted" title={review.root ?? undefined}>
                  {baseName(review.root)} · {describeReview(review)}
                </span>
              </span>
              <span
                className={cn(
                  'shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium',
                  review.state === 'done' ? 'bg-success-muted text-success-fg' : 'bg-accent-muted text-accent',
                )}
              >
                {review.state === 'done' ? 'Done' : 'Open'}
              </span>
              <span className="w-20 shrink-0 text-right text-xs tabular-nums text-text-muted">{whenAgo(review.updatedAt)}</span>
            </button>
          </li>
        ))}
      </ul>
      {!all && reviews.length > SHOWN_AT_FIRST && (
        <button
          type="button"
          onClick={() => setAll(true)}
          className="mt-2 rounded-sm px-1 text-xs text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          Show all {reviews.length.toLocaleString()} reviews
        </button>
      )}
    </>
  );
}
