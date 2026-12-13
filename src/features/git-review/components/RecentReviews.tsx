import { useState } from 'react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { reviewLensOf, reviewSourceKindOf, type DomainComparisonSpecDto, type ReviewSourceKindDto } from '../api/reviewTypes';
import { baseName, describeComparison } from '../model/comparison';
import { defaultLensLabel, isGitSource, isSingleDocumentReview, sourceKindLabel } from '../model/contentKind';
import { lineStats, plural, whenAgo } from '../model/format';

/** Reviews listed before the rest are asked for. */
const SHOWN_AT_FIRST = 10;

export interface RecentReviewsProps {
  reviews: readonly Wire.GitReviewSummaryDto[];
  onOpen: (reviewId: string) => void;
}

const SOURCE_PILL_TONES: Record<ReviewSourceKindDto, string> = {
  document: 'bg-sky-500/10 text-sky-700 dark:text-sky-300',
  document_comparison: 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300',
  folder_baseline: 'bg-amber-500/10 text-amber-700 dark:text-amber-300',
  folder_comparison: 'bg-amber-500/10 text-amber-700 dark:text-amber-300',
  git: 'bg-surface-raised text-text-secondary',
  change_request: 'bg-violet-500/10 text-violet-700 dark:text-violet-300',
};

/** What a review holds, in one line: its size, and the discussions still open. */
function describeReview(review: Wire.GitReviewSummaryDto, singleDoc: boolean): string {
  const parts: string[] = [];
  if (singleDoc) {
    parts.push(plural(review.filesChanged, 'document', 'documents'));
  } else {
    parts.push(`${lineStats(review.added, review.removed, review.statsComplete)} · ${plural(review.filesChanged, 'file', 'files')}`);
  }
  if (review.openDiscussions > 0) parts.push(plural(review.openDiscussions, 'open discussion', 'open discussions'));
  return parts.join(' · ');
}

/** The reviews already made, most recently updated first, with their source kind, lens, state and size. */
export function RecentReviews({ reviews, onOpen }: RecentReviewsProps) {
  const [all, setAll] = useState(false);
  const shown = all ? reviews : reviews.slice(0, SHOWN_AT_FIRST);

  return (
    <>
      <ul className="border-t border-border-subtle">
        {shown.map((review) => {
          const comparison = review.comparison as DomainComparisonSpecDto;
          const sourceKind = reviewSourceKindOf({
            sourceKind: (review as { sourceKind?: ReviewSourceKindDto }).sourceKind,
            comparison,
          });
          const lens = reviewLensOf(review as { lens?: ReturnType<typeof reviewLensOf> });
          const singleDoc = isSingleDocumentReview(comparison);
          const originLabel = isGitSource(sourceKind) ? baseName(review.root) : describeComparison(comparison);

          return (
            <li key={review.id} className="border-b border-border-subtle">
              <button
                type="button"
                onClick={() => onOpen(review.id)}
                className="flex w-full flex-wrap items-center gap-x-3 gap-y-1 rounded-sm px-1 py-3 text-left transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.04)] focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
              >
                <span className="min-w-0 flex-1 basis-56">
                  <span className="flex items-center gap-2">
                    <span className="truncate text-ui font-medium text-text-primary">{review.title}</span>
                    <span
                      className={cn(
                        'shrink-0 rounded-full px-2 py-0.5 text-[10px] font-medium leading-tight',
                        SOURCE_PILL_TONES[sourceKind],
                      )}
                    >
                      {sourceKindLabel(sourceKind)}
                    </span>
                    {lens.kind !== 'auto' && (
                      <span className="shrink-0 rounded-full border border-border-subtle bg-surface px-2 py-0.5 text-[10px] font-medium leading-tight text-text-secondary">
                        {defaultLensLabel(lens)}
                      </span>
                    )}
                  </span>
                  <span className="mt-0.5 block truncate text-xs text-text-muted" title={review.root ?? undefined}>
                    {originLabel} · {describeReview(review, singleDoc)}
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
          );
        })}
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
