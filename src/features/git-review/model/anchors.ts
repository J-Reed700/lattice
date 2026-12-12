/**
 * Which lines a reader picked, in the terms the store, the chat and the
 * composer use: a path, a side of the comparison and a run of that side's
 * lines (design §12.3). Pure: the editors report what was picked, this decides
 * which side it is on and keeps it inside the file. It also says where a
 * discussion's block goes in the editor that shows its lines (design §12.4).
 */

import type * as Wire from '@/lib/bindings';
import type { LineRange } from '@/lib/code/lineSelection';

import type { DiffMode, LineSelection } from '../stores/reviewViewStore';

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

// Discussions: anchors and where their blocks go (design §4.4, §12.4) ----------------

/** Where a run of lines ends. */
export const lastLineOf = ({ startLine, lineCount }: Pick<LineSelection, 'startLine' | 'lineCount'>): number =>
  startLine + Math.max(1, lineCount) - 1;

/**
 * The path an anchor on `side` of a file names. A column is keyed by the file's
 * own path, but the base's lines are of the file as the base had it: a renamed
 * file's are under the name it had, as the backend looks them up.
 */
export const anchorPath = (file: { path: string; oldPath: string | null }, side: Side): string =>
  side === 'base' ? (file.oldPath ?? file.path) : file.path;

/**
 * The lines a reader picked, as the anchor a new discussion is made on.
 * `oldPath` is the name the file had before a rename or copy, if it has one.
 */
export function selectionToAnchor(snapshotId: string, selection: LineSelection, oldPath: string | null = null): Wire.AnchorDto {
  const { side, path, startLine, lineCount } = selection;
  return { snapshotId, side, path: anchorPath({ path, oldPath }, side), startLine, lineCount };
}

/** The lines a discussion is anchored to, as a selection. */
export function anchorToSelection({ path, side, startLine, lineCount }: Wire.AnchorDto): LineSelection {
  return { path, side, startLine, lineCount };
}

export const sameSelection = (a: LineSelection | null, b: LineSelection | null): boolean =>
  a === b ||
  (a !== null &&
    b !== null &&
    a.path === b.path &&
    a.side === b.side &&
    a.startLine === b.startLine &&
    a.lineCount === b.lineCount);

/**
 * Where a position of the old text is in the new text of a unified view. Lines the change touched are drawn above
 * the new lines that took their place, so a position inside one is where those start; a position past a change is
 * moved by how much longer or shorter the new text came out. `chunks` are the changed runs, in order, as the merge
 * view keeps them (`toA`/`toB` are one past their last line).
 */
export function headPositionOf(
  chunks: ReadonlyArray<{ fromA: number; toA: number; fromB: number; toB: number }>,
  posA: number,
): number {
  let shift = 0;
  for (const chunk of chunks) {
    if (posA < chunk.fromA) break;
    if (posA < chunk.toA) return chunk.fromB;
    shift += chunk.toB - chunk.fromB - (chunk.toA - chunk.fromA);
  }
  return posA + shift;
}

/** A text's lines as the backend counts them: a line ends at `\n`, and a final `\n` starts no line. */
export function textLines(text: string | null): string[] {
  if (text === null || text === '') return [];
  return (text.endsWith('\n') ? text.slice(0, -1) : text).split('\n');
}

/** The lines `startLine ..` (1-based) of `count` lines of a text, to quote or to prefill a suggestion with. */
export function quoteLines(text: string | null, startLine: number, count: number): string[] {
  return textLines(text).slice(Math.max(0, startLine - 1), Math.max(0, startLine - 1) + Math.max(0, count));
}

const spanOf = (change: Wire.LineChangeDto, side: Side): Wire.LineSpanDto => (side === 'head' ? change.new : change.old);
const opposite = (side: Side): Side => (side === 'head' ? 'base' : 'head');

/**
 * The line of the other version that an unchanged line is, or `null` for a
 * line inside a change, which has no counterpart. Every change before the line
 * moves it by the difference of its two spans.
 */
export function otherSideLine(diff: Wire.TextDiffDto, side: Side, line: number): number | null {
  let shift = 0;
  for (const change of diff.changes) {
    const own = spanOf(change, side);
    if (line < own.start) break;
    if (line < own.start + own.count) return null;
    shift += spanOf(change, opposite(side)).count - own.count;
  }
  return line + shift;
}

/**
 * The change a reader means by "the current change": the one holding `line`
 * of `side`, else the next one after it, else the last. It is the lines the
 * change added or replaced, or the lines it removed when it only removed.
 */
export function changeNear(
  diff: Wire.TextDiffDto,
  line: number,
  side: Side = 'head',
): Pick<LineSelection, 'side' | 'startLine' | 'lineCount'> | null {
  const found =
    diff.changes.find((change) => {
      const span = spanOf(change, side);
      return span.start + Math.max(1, span.count) - 1 >= line;
    }) ?? diff.changes[diff.changes.length - 1];
  if (!found) return null;
  const own = spanOf(found, side);
  if (own.count > 0) return { side, startLine: own.start, lineCount: own.count };
  const other = spanOf(found, opposite(side));
  return { side: opposite(side), startLine: other.start, lineCount: other.count };
}

export type NoteTone = 'open' | 'resolved' | 'draft' | 'tangent';

/** What the gutter says for the lines a block is about. */
export interface NoteInfo {
  tone: NoteTone;
  label: string;
  /** How many comments the block holds. */
  count: number;
  /** The block is folded to a line, so the marker would unfold it. */
  folded: boolean;
  /** What hovering the marker shows of the block: its words, a line or two. */
  preview?: string;
}

/** A block as a column asks for it: under `endLine` of one version, with a marker on its lines. */
export interface BlockAt {
  key: string;
  side: Side;
  startLine: number;
  endLine: number;
  /** `null` for a block with no lines of its own, such as the composer. */
  note: NoteInfo | null;
}

/** A block in the editor that draws it. */
export interface PlacedBlock {
  key: string;
  /** The line of that editor's document the block goes under, or above when `above` says so. */
  line: number;
  /** Removed lines of a unified view are widgets between the head's lines: their block goes above the line that follows them. */
  above: boolean;
  /** A stand-in as tall as the block, in the other pane of a split view, so the lines after it stay level. */
  ghost: boolean;
  /** The lines of this editor the gutter marks. */
  marks: readonly number[];
  note: NoteInfo | null;
}

export interface BlockLayout {
  diff: Wire.TextDiffDto;
  mode: DiffMode;
  /** The one version an added or deleted file shows; `null` when both are shown. */
  sided: Side | null;
}

/** A discussion on a longer run than this is marked on its first lines only. */
const MAX_MARKED_LINES = 200;

interface Spot {
  editor: Side;
  line: number;
  above: boolean;
}

/** Which editor draws `line` of `side`, at which of its lines; `null` where no editor does. */
function spotOf({ diff, mode, sided }: BlockLayout, side: Side, line: number): Spot | null {
  if (sided !== null) return side === sided ? { editor: sided, line, above: false } : null;
  if (mode === 'split' || side === 'head') return { editor: side, line, above: false };
  // A unified view has the head's lines only. Removed lines are widgets above the line after them.
  const removed = diff.changes.find(
    (change) => change.old.count > 0 && line >= change.old.start && line < change.old.start + change.old.count,
  );
  if (removed) return { editor: 'head', line: removed.new.start, above: true };
  const head = otherSideLine(diff, 'base', line);
  return head === null ? null : { editor: 'head', line: head, above: false };
}

/**
 * Where each block goes: in the editor that shows the version its lines are
 * of (a split view's pane, or the one editor of a unified view or of an added
 * or deleted file), under its last line. In a split view a block on a line
 * that did not change also puts a stand-in in the other pane, since the merge
 * view levels the panes only where a change starts and ends.
 */
export function placeBlocks(blocks: readonly BlockAt[], layout: BlockLayout): Record<Side, PlacedBlock[]> {
  const placed: Record<Side, PlacedBlock[]> = { base: [], head: [] };
  for (const block of blocks) {
    const end = spotOf(layout, block.side, block.endLine);
    if (!end) continue;
    const marks: number[] = [];
    if (block.note && !end.above) {
      const last = Math.min(block.endLine, block.startLine + MAX_MARKED_LINES - 1);
      for (let line = block.startLine; line <= last; line += 1) {
        const spot = spotOf(layout, block.side, line);
        if (spot && !spot.above && spot.editor === end.editor) marks.push(spot.line);
      }
    }
    placed[end.editor].push({ key: block.key, line: end.line, above: end.above, ghost: false, marks, note: block.note });
    if (layout.mode === 'split' && layout.sided === null && !end.above) {
      const across = otherSideLine(layout.diff, block.side, block.endLine);
      if (across !== null) {
        placed[opposite(block.side)].push({ key: block.key, line: across, above: false, ghost: true, marks: [], note: null });
      }
    }
  }
  return placed;
}
