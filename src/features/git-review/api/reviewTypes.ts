import type * as Wire from '@/lib/bindings';

/** Where a reviewed document comes from, matching `crates/lattice-core`'s `DocumentSourceDto`. */
export type DocumentSourceDto =
  | { kind: 'file'; path: string }
  | { kind: 'library'; documentId: string; title: string };

/** High-level source family a review reads from, matching `ReviewSourceKindDto`. */
export type ReviewSourceKindDto =
  | 'git'
  | 'change_request'
  | 'document'
  | 'document_comparison'
  | 'folder_baseline'
  | 'folder_comparison';

/** Review framing kind, matching `ReviewLensKindDto`. */
export type ReviewLensKindDto =
  | 'auto'
  | 'general'
  | 'code'
  | 'editorial'
  | 'research'
  | 'contract'
  | 'custom';

/** Lens attached to a review, matching `ReviewLensDto`. */
export interface ReviewLensDto {
  kind: ReviewLensKindDto;
  name: string | null;
  rubric: string | null;
}

/** Saved reusable review lens stored in `review_lenses`, matching `SavedReviewLensDto`. */
export interface SavedReviewLensDto {
  id: string;
  name: string;
  kind: ReviewLensKindDto;
  rubric: string;
  position: number;
  createdAt: number;
  updatedAt: number;
}

/** Input for creating or updating a saved reusable review lens, matching `SaveReviewLensInputDto`. */
export interface SaveReviewLensInputDto {
  id?: string | null;
  name: string;
  kind: ReviewLensKindDto;
  rubric: string;
  position?: number | null;
}

/** All comparison specs supported by Review (Git, change requests, documents, and folders). */
export type DomainComparisonSpecDto =
  | Wire.ComparisonSpecDto
  | { mode: 'document'; head: DocumentSourceDto }
  | { mode: 'document_comparison'; base: DocumentSourceDto; head: DocumentSourceDto }
  | { mode: 'folder_baseline'; root: string }
  | { mode: 'folder_comparison'; baseRoot: string; headRoot: string };

/** Review summary carrying optional lens/sourceKind for compatibility across regenerated bindings. */
export type ReviewSummaryDto = Omit<Wire.GitReviewSummaryDto, 'comparison'> & {
  comparison: DomainComparisonSpecDto;
  lens?: ReviewLensDto;
  sourceKind?: ReviewSourceKindDto;
};

/** Review detail carrying optional lens/sourceKind for compatibility across regenerated bindings. */
export type ReviewDetailDto = Omit<Wire.GitReviewDto, 'comparison'> & {
  comparison: DomainComparisonSpecDto;
  lens?: ReviewLensDto;
  sourceKind?: ReviewSourceKindDto;
};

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
