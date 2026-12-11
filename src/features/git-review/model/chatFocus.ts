import type * as Wire from '@/lib/bindings';

import { activeRules, type Filter } from './filter';

import type { LineSelection } from '../stores/reviewViewStore';

/** What the page knows of the reader's place, which a turn of the review's chat carries. */
export interface FocusInput {
  reviewId: string;
  /** The round on screen: the backend drops a focus that names any other. */
  snapshotId: string;
  focusedPath: string | null;
  selection: LineSelection | null;
  /** The columns on screen, in strip order. */
  visiblePaths: readonly string[];
  /** What the reader filtered the columns by; `null` while it is not known. */
  filter: Filter | null;
}

/**
 * The focus a turn carries (design §10.3): the column the reader is in, which
 * side and which lines they picked, and the columns on screen. A selection
 * names its own file, so when the reader focused another column afterwards the
 * selection still wins: path, side and lines are always one place. A filter in
 * force goes too, so the model's list of changed files is the reader's. `null`
 * when there is nothing to say, so the backend does not get an empty focus.
 */
export function gitReviewFocus({
  reviewId,
  snapshotId,
  focusedPath,
  selection,
  visiblePaths,
  filter,
}: FocusInput): Wire.GitReviewFocusDto | null {
  const path = selection?.path ?? focusedPath;
  const visible = [...new Set(path !== null && visiblePaths.length === 0 ? [path] : visiblePaths)];
  const filtered = filter !== null && activeRules(filter).length > 0;
  if (path === null && visible.length === 0 && !filtered) return null;
  return {
    reviewId,
    snapshotId,
    path,
    side: selection?.side ?? null,
    selection: selection ? { start: selection.startLine, count: selection.lineCount } : null,
    visiblePaths: visible,
    ...(filtered ? { filter } : {}),
  };
}

/** A selection as the strip's `onAskChat` hands it over: lines of one side of one file, or none. */
export interface AskFocus {
  path: string;
  side: 'base' | 'head';
  selection: { start: number; count: number } | null;
}

/** The store's selection for a strip's focus; `null` when no lines were picked. */
export function selectionOf(focus: AskFocus): LineSelection | null {
  if (!focus.selection) return null;
  return { path: focus.path, side: focus.side, startLine: focus.selection.start, lineCount: focus.selection.count };
}

/** "line 12" or "lines 10–24". */
export function describeLines({ startLine, lineCount }: Pick<LineSelection, 'startLine' | 'lineCount'>): string {
  const last = startLine + Math.max(1, lineCount) - 1;
  return last === startLine ? `line ${startLine}` : `lines ${startLine}–${last}`;
}

/** The last segment of a path. */
export const fileName = (path: string): string => path.split('/').pop() ?? path;

/** The selection chip's text: `lines 11–12 · a.rs (head)`. */
export const selectionLabel = (selection: LineSelection): string =>
  `${describeLines(selection)} · ${fileName(selection.path)} (${selection.side})`;
