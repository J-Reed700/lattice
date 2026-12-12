/**
 * Where a review can be edited (design §12.13): only the files on disk, and
 * only a file that is text, whole and valid. Pure: the page says why the toggle
 * is off, a column says why its file is read-only.
 */

import type * as Wire from '@/lib/bindings';

/**
 * Why the review's files can't be edited, in words for the toggle's tooltip; `null` when they can.
 * Edit saves to the files on disk, so only a review whose head is the working tree has any to save.
 */
export function editBlockedReason(review: Pick<Wire.GitReviewDto, 'root' | 'snapshot'>): string | null {
  if (review.snapshot.headKind === 'commit') return 'This review compares commits, which are history';
  if (review.snapshot.headKind === 'index') return 'Staged changes are read from the index';
  if (review.root === null) return "This review isn't of a folder on this computer";
  return null;
}

/**
 * Why one file of the round can't be edited, in words; `null` when it can. The
 * round's two versions say what the file is, before it is read for editing:
 * a file is saved whole, and as text, or not at all.
 */
export function columnEditBlock(
  file: Pick<Wire.FileChangeDto, 'status' | 'binary'>,
  base: Wire.FileSideDto | null,
  head: Wire.FileSideDto | null,
): string | null {
  if (file.status === 'deleted') return 'The file is deleted in this review';
  if (file.status === 'submodule') return 'A submodule is not a file';
  if (head === null) return 'This file has no new version to edit';
  const sides = [base, head];
  if (file.binary || sides.some((side) => side?.binary)) return 'Binary files are not edited here';
  if (sides.some((side) => side?.tooLarge)) return 'This file is too large to edit';
  if (sides.some((side) => side?.lfs)) return 'This file is stored with Git LFS; the file on disk is its pointer';
  if (sides.some((side) => side?.lossy)) return "This file isn't valid UTF-8, and saving it would change its bytes";
  return null;
}
