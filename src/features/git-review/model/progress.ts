/**
 * How far through the change the reader is (design §12.12): the files they
 * have viewed against the files the review shows, and in words. A file changed
 * since it was viewed is not viewed any more. Pure.
 */

import type * as Wire from '@/lib/bindings';

import { plural } from './format';

export interface Progress {
  viewed: number;
  total: number;
  /** Viewed once, then changed: they want another look. */
  changedSince: number;
  /** 0 to 1; an empty review has none to do. */
  fraction: number;
  /** Every file viewed (and there is at least one). */
  complete: boolean;
}

export function reviewProgress(files: ReadonlyArray<Pick<Wire.FileChangeDto, 'viewed'>>): Progress {
  const total = files.length;
  const viewed = files.filter((file) => file.viewed === 'yes').length;
  const changedSince = files.filter((file) => file.viewed === 'changedSince').length;
  return { viewed, total, changedSince, fraction: total === 0 ? 0 : viewed / total, complete: total > 0 && viewed === total };
}

/** "14 of 23 viewed", "All 23 files viewed", or "No files". */
export function describeProgress({ viewed, total, complete }: Progress): string {
  if (total === 0) return 'No files';
  return complete ? `All ${plural(total, 'file', 'files')} viewed` : `${viewed.toLocaleString()} of ${total.toLocaleString()} viewed`;
}
