import type { GitReviewFocusDto, LinesDto, RevisionTargetDto } from '@/lib/bindings';

/**
 * The surface that shows a review's change set, as `folderThreadHost` is the
 * surface that shows a folder. Chat reaches Review only through this: what a
 * turn from the review's thread carries, and where a line reference in an
 * answer opens. Review registers itself while its page is open; with nothing
 * registered a turn carries no focus and a line reference opens nothing.
 */
export interface ReviewThreadHost {
  /** The repository folder this open review belongs to, or a getter for it. */
  root?: string | null | (() => string | null);
  /** The column in focus, the lines picked and the columns on screen while the page shows `reviewId`, else null. */
  focusFor: (reviewId: string) => GitReviewFocusDto | null;
  /** Show a version of a file the review read, at `range` when the reference names lines. */
  reveal: (target: RevisionTargetDto, range: LinesDto | null) => void;
  /** Show a file as the folder holds it on disk, at `range` when the reference names lines. */
  revealOnDisk: (path: string, range: LinesDto | null) => void;
}

let host: ReviewThreadHost | null = null;

function normalizeRoot(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  return trimmed || path;
}

export function setReviewThreadHost(next: ReviewThreadHost | null): void {
  host = next;
}

/**
 * True when the mounted review page owns `root`. A code tangent opened from a
 * review reads the repository folder without binding `reviewId` (so it does
 * not attach review-drafting tools), yet clicking its file references while
 * that review is open should reveal them in the review rather than in the
 * unmounted Explorer.
 */
export function isReviewHostingRoot(root: string | null): boolean {
  if (!root || !host?.root) return false;
  const hosted = typeof host.root === 'function' ? host.root() : host.root;
  if (!hosted) return false;
  return normalizeRoot(hosted) === normalizeRoot(root);
}

export function reviewFocusFor(reviewId: string): GitReviewFocusDto | null {
  return host?.focusFor(reviewId) ?? null;
}

export function revealInReview(target: RevisionTargetDto, range: LinesDto | null): void {
  host?.reveal(target, range);
}

export function revealOnDiskInReview(path: string, range: LinesDto | null): void {
  host?.revealOnDisk(path, range);
}
