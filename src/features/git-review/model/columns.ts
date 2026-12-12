/**
 * How the columns are ordered and sized (design §12.2): pure functions over
 * the backend's file list and the view's preferences. The order is
 * presentation only (§5.5, rule 6): the backend decides which files there are
 * and how many lines each changed; this decides where they sit.
 */

import type * as Wire from '@/lib/bindings';

import { statusLabel } from './filter';
import {
  MAX_COLUMN_PX,
  MIN_COLUMN_PX,
  type ColumnOrder,
  type ColumnWidth,
  type DiffMode,
} from '../stores/reviewViewStore';

/** What the layout reads of a file. */
export type ColumnFile = Pick<Wire.FileChangeDto, 'path' | 'added' | 'removed' | 'openDiscussions' | 'viewed'>;

/** A collapsed column is a strip with the file's name rotated down it. */
export const COLLAPSED_PX = 36;
/** The thin divider that starts a directory. */
export const DIVIDER_PX = 22;
/** What `[` and `]` change a column's width by. */
export const WIDTH_STEP_PX = 80;

/**
 * Whether a column shows its file since an earlier round (design §12.2): a round was chosen and it is before the
 * latest (a refresh can make the chosen round the latest). What it shows then are the lines of a comparison,
 * which are not the round's own, so nothing is written on them.
 */
export const isComparing = (since: number | null, latestRound: number | undefined): boolean =>
  since !== null && since >= 1 && since < (latestRound ?? 1);

/** Lines changed, or `null` while the backend has not counted them. */
function changedLines({ added, removed }: ColumnFile): number | null {
  return added === null || removed === null ? null : added + removed;
}

/** `files` ordered; a sort that keeps the backend's order among equals. */
function sortedBy<T>(files: readonly T[], compare: (a: T, b: T) => number): T[] {
  return files
    .map((file, index) => ({ file, index }))
    .sort((a, b) => compare(a.file, b.file) || a.index - b.index)
    .map(({ file }) => file);
}

/**
 * The files in the order the strip shows them. `tree` is the backend's;
 * `largest` puts the most changed lines first and files not counted yet last;
 * `discussions` the most open ones first; `unviewed` the files not marked
 * viewed (including those changed since) before the viewed ones.
 */
export function orderColumns<T extends ColumnFile>(files: readonly T[], order: ColumnOrder): T[] {
  switch (order) {
    case 'tree':
      return [...files];
    case 'largest':
      return sortedBy(files, (a, b) => {
        const [lines, other] = [changedLines(a), changedLines(b)];
        if (lines === null || other === null) return Number(lines === null) - Number(other === null);
        return other - lines;
      });
    case 'discussions':
      return sortedBy(files, (a, b) => b.openDiscussions - a.openDiscussions);
    case 'unviewed':
      return sortedBy(files, (a, b) => Number(a.viewed === 'yes') - Number(b.viewed === 'yes'));
  }
}

export const clampWidth = (px: number): number => Math.round(Math.min(MAX_COLUMN_PX, Math.max(MIN_COLUMN_PX, px)));

/**
 * What a column is wide when the reader has not dragged it: the chosen pixels
 * (twice as many in split view, which has two panes), or the strip's width
 * shared by 1, 2 or 3 columns.
 */
export function defaultColumnPx(width: ColumnWidth, mode: DiffMode, stripPx: number): number {
  if (width.kind === 'fit') return clampWidth(stripPx / width.across);
  return clampWidth(mode === 'split' ? width.px * 2 : width.px);
}

/** A column's width: the one the reader dragged it to, else the default. */
export function columnWidth(overrides: Readonly<Record<string, number>> | undefined, path: string, defaultPx: number): number {
  const own = overrides?.[path];
  return own === undefined ? defaultPx : clampWidth(own);
}

/** The directory a path sits in; empty for a file at the top. */
export function directoryOf(path: string): string {
  const cut = path.lastIndexOf('/');
  return cut < 0 ? '' : path.slice(0, cut);
}

/** Whether a divider starts each column: its directory is not the one before it. */
export function dividersBefore(paths: readonly string[]): boolean[] {
  return paths.map((path, index) => index > 0 && directoryOf(path) !== directoryOf(paths[index - 1] ?? path));
}

/** Where the columns sit along the strip. A slot is a column and the divider before it, if any. */
export interface ColumnLayout {
  /** Each column's own width. */
  widths: number[];
  /** Whether a divider starts each slot. */
  dividers: boolean[];
  /** The width of each slot. */
  sizes: number[];
  /** Where each slot starts: what the strip snaps to. */
  offsets: number[];
  total: number;
}

export interface LayoutInput {
  paths: readonly string[];
  /** The width of each uncollapsed column; the reader's own, else the default. */
  widthOf: (path: string) => number;
  isCollapsed: (path: string) => boolean;
  dividers: readonly boolean[];
}

export function layoutColumns({ paths, widthOf, isCollapsed, dividers }: LayoutInput): ColumnLayout {
  const widths = paths.map((path) => (isCollapsed(path) ? COLLAPSED_PX : widthOf(path)));
  const flags = paths.map((_path, index) => dividers[index] === true);
  const sizes = widths.map((width, index) => width + (flags[index] ? DIVIDER_PX : 0));
  const offsets: number[] = [];
  let total = 0;
  for (const size of sizes) {
    offsets.push(total);
    total += size;
  }
  return { widths, dividers: flags, sizes, offsets, total };
}

/** The index a step lands on: clamped to the strip's ends, never wrapping. */
export const stepIndex = (index: number, step: 1 | -1, count: number): number =>
  Math.min(Math.max(index + step, 0), Math.max(count - 1, 0));

export const lastIndex = (count: number): number => Math.max(count - 1, 0);

/** The next column after `index` that is not marked viewed, or `null`; it does not wrap. */
export function nextUnviewedIndex(files: readonly Pick<ColumnFile, 'viewed'>[], index: number): number | null {
  const found = files.findIndex((file, at) => at > index && file.viewed !== 'yes');
  return found < 0 ? null : found;
}

/** The slot whose start is nearest to `x`, for finding the column at the strip's left edge. */
export function indexAtOffset(offsets: readonly number[], x: number): number {
  let low = 0;
  let high = offsets.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if ((offsets[middle] ?? 0) <= x) low = middle;
    else high = middle - 1;
  }
  const after = offsets[low + 1];
  return after !== undefined && after - x < x - (offsets[low] ?? 0) ? low + 1 : low;
}

/** What is announced when a column becomes the current one: "src/a.rs, modified, 3 of 14". */
export function describeColumn(file: Pick<Wire.FileChangeDto, 'path' | 'status'>, index: number, count: number): string {
  return `${file.path}, ${statusLabel(file.status).toLowerCase()}, ${index + 1} of ${count}`;
}
