/**
 * Which lines a reader picked, in the terms the store and, later, the chat
 * and the composer use: a path, a side of the comparison and a run of that
 * side's lines (design §12.3). Pure: the editors report what was picked, this
 * decides which side it is on and keeps it inside the file.
 */

import type { LineRange } from '@/lib/code/lineSelection';

import type { LineSelection } from '../stores/reviewViewStore';

export type Side = LineSelection['side'];

/** How many lines each version of the file has, by the backend's count. */
export interface LineCounts {
  base: number;
  head: number;
}

/** What was picked, and where. */
export type Picked =
  /** In an editor that shows one version: either pane of a split view, or the only editor of an added or deleted file. */
  | { kind: 'editor'; side: Side; range: LineRange }
  /**
   * In a unified view, which shows the head's lines with the removed ones
   * between them. Either run, or both when the pick crosses from one to the
   * other.
   */
  | { kind: 'unified'; head: LineRange | null; removed: LineRange | null };

/** `range` inside lines `1 ..= count`, or `null` when none of it is. */
function clip(range: LineRange | null, count: number): LineRange | null {
  if (!range) return null;
  const startLine = Math.max(1, range.startLine);
  const endLine = Math.min(count, range.endLine);
  return endLine >= startLine ? { startLine, endLine } : null;
}

function onSide(path: string, side: Side, range: LineRange | null, count: number): LineSelection | null {
  const lines = clip(range, count);
  return lines ? { path, side, startLine: lines.startLine, lineCount: lines.endLine - lines.startLine + 1 } : null;
}

/**
 * The selection a pick makes. An editor of one version picks that version's
 * lines. In a unified view removed lines are the base's and anything else is
 * the head's; a pick across both is the head's lines (the removed lines'
 * quote comes with discussions). Lines past the end of the file are dropped,
 * and a pick left with none is no selection.
 */
export function pickedToSelection(path: string, picked: Picked, counts: LineCounts): LineSelection | null {
  if (picked.kind === 'editor') return onSide(path, picked.side, picked.range, counts[picked.side]);
  // The head's lines win where the pick holds both kinds.
  return picked.head
    ? onSide(path, 'head', picked.head, counts.head)
    : onSide(path, 'base', picked.removed, counts.base);
}

/**
 * The lines of `side` the selection holds, for painting them in that side's
 * editor; `null` when the selection is in another file or on the other side.
 */
export function selectedRange(selection: LineSelection | null, path: string, side: Side): LineRange | null {
  if (selection?.path !== path || selection.side !== side) return null;
  return { startLine: selection.startLine, endLine: selection.startLine + selection.lineCount - 1 };
}

/** Whether a picked run of lines is the same as another, for not painting what is already painted. */
export const sameRange = (a: LineRange | null, b: LineRange | null): boolean =>
  a === b || (a !== null && b !== null && a.startLine === b.startLine && a.endLine === b.endLine);
