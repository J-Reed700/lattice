import type * as Wire from '@/lib/bindings';

/** Where a reviewed document comes from, re-exported directly from generated bindings. */
export type DocumentSourceDto = Wire.DocumentSourceDto;

/** High-level source family a review reads from, re-exported directly from generated bindings. */
export type ReviewSourceKindDto = Wire.ReviewSourceKindDto;

/** Review framing kind, re-exported directly from generated bindings. */
export type ReviewLensKindDto = Wire.ReviewLensKindDto;

/** Lens attached to a review, re-exported directly from generated bindings. */
export type ReviewLensDto = Wire.ReviewLensDto;

/** Saved reusable review lens stored in `review_lenses`, re-exported directly from generated bindings. */
export type SavedReviewLensDto = Wire.SavedReviewLensDto;

/** Input for creating or updating a saved reusable review lens, re-exported directly from generated bindings. */
export type SaveReviewLensInputDto = Wire.SaveReviewLensInputDto;

/** All comparison specs supported by Review (Git, change requests, documents, and folders). */
export type DomainComparisonSpecDto = Wire.ComparisonSpecDto;

/** Review summary from generated bindings. */
export type ReviewSummaryDto = Wire.GitReviewSummaryDto;

/** Review detail from generated bindings. */
export type ReviewDetailDto = Wire.GitReviewDto;

/** Default review lens when none is explicitly chosen. */
export const DEFAULT_REVIEW_LENS: ReviewLensDto = {
  kind: 'auto',
  name: null,
  rubric: null,
};

/** Derive the source family from a comparison specification. */
export function sourceKindFromComparison(comparison: DomainComparisonSpecDto): ReviewSourceKindDto {
  switch (comparison.mode) {
    case 'uncommitted':
    case 'staged':
    case 'unstaged':
    case 'branch':
    case 'commit':
    case 'range':
      return 'git';
    case 'change_request':
      return 'change_request';
    case 'document':
      return 'document';
    case 'document_comparison':
      return 'document_comparison';
    case 'folder_baseline':
      return 'folder_baseline';
    case 'folder_comparison':
      return 'folder_comparison';
  }
}

/** Read a review's lens, falling back to the default Auto lens if absent. */
export function reviewLensOf(review: { lens?: ReviewLensDto }): ReviewLensDto {
  return review.lens ?? DEFAULT_REVIEW_LENS;
}

/** Read a review's source kind, deriving from its comparison if absent. */
export function reviewSourceKindOf(review: {
  sourceKind?: ReviewSourceKindDto;
  comparison: DomainComparisonSpecDto;
}): ReviewSourceKindDto {
  return review.sourceKind ?? sourceKindFromComparison(review.comparison);
}
