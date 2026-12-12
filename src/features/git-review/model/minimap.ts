/**
 * A file's change as a thin strip (design §12.12): where along the file the
 * changes are, as a row of cells shaded by how much each holds, drawn as one
 * CSS gradient so a map of two hundred files costs two hundred elements, not
 * thousands. The cells come from the diff when the diff has been read; until
 * then the strip is only how big the change is, from the counts the file list
 * already has. Pure: no DOM, no colour but the app's tokens.
 */

import type * as Wire from '@/lib/bindings';

export const MINIMAP_CELLS = 28;

/** How much of a cell was added and removed, each from 0 (none) to 1 (all of it). */
export interface MinimapCell {
  added: number;
  removed: number;
}

/** A change is always visible, however small: a one-line edit in a long file would otherwise vanish. */
const PRESENCE = 0.42;

const NONE: MinimapCell = { added: 0, removed: 0 };

const weight = (lines: number, span: number): number => (lines > 0 ? Math.min(1, PRESENCE + ((1 - PRESENCE) * lines) / span) : 0);

/**
 * The cells of a file of `lines` lines (its head's, as the backend counts them).
 * Added lines are drawn where they are; removed lines where they were taken
 * from, which is a point in the head's lines.
 */
export function minimapCells(changes: readonly Wire.LineChangeDto[], lines: number, cells = MINIMAP_CELLS): MinimapCell[] {
  const total = Math.max(1, lines);
  const span = total / cells;
  const added = new Array<number>(cells).fill(0);
  const removed = new Array<number>(cells).fill(0);
  const cellOf = (line: number) => Math.min(cells - 1, Math.max(0, Math.floor(((line - 1) / total) * cells)));
  for (const change of changes) {
    const first = change.new.start;
    for (let line = first; line < first + change.new.count; line += 1) {
      const cell = cellOf(line);
      added[cell] = (added[cell] ?? 0) + 1;
    }
    if (change.old.count > 0) {
      const cell = cellOf(first);
      removed[cell] = (removed[cell] ?? 0) + change.old.count;
    }
  }
  return added.map((count, cell) => ({ added: weight(count, span), removed: weight(removed[cell] ?? 0, span) }));
}

/** A cell's colour: the app's change colours, mixed to the accent where it holds both. */
function cellColour({ added, removed }: MinimapCell): string {
  if (added === 0 && removed === 0) return 'transparent';
  if (added > 0 && removed > 0) return `hsl(var(--accent) / ${(0.35 + 0.55 * Math.max(added, removed)).toFixed(2)})`;
  if (added > 0) return `hsl(var(--success) / ${(0.3 + 0.6 * added).toFixed(2)})`;
  return `hsl(var(--danger) / ${(0.3 + 0.6 * removed).toFixed(2)})`;
}

/** A hard-edged gradient, one band per run of cells of one colour; `none` for a file with nothing to show. */
export function minimapGradient(cells: readonly MinimapCell[], direction: 'to right' | 'to bottom' = 'to right'): string {
  if (cells.every((cell) => cell.added === 0 && cell.removed === 0)) return 'none';
  const stops: string[] = [];
  const edge = (at: number) => `${((at / cells.length) * 100).toFixed(2)}%`;
  let from = 0;
  while (from < cells.length) {
    const colour = cellColour(cells[from] ?? NONE);
    let to = from + 1;
    while (to < cells.length && cellColour(cells[to] ?? NONE) === colour) to += 1;
    stops.push(`${colour} ${edge(from)}`, `${colour} ${edge(to)}`);
    from = to;
  }
  return `linear-gradient(${direction}, ${stops.join(', ')})`;
}

/**
 * How big a change is when the diff has not been read: a bar as long as the
 * change is against the biggest in the review (by its square root, so a
 * ten-line change is not a hair beside a thousand-line one), added in green
 * and removed in red. `none` when the counts are not in yet or there is no change.
 */
export function sizeGradient(
  added: number | null,
  removed: number | null,
  biggest: number,
  direction: 'to right' | 'to bottom' = 'to right',
): string {
  if (added === null || removed === null || added + removed === 0 || biggest <= 0) return 'none';
  const length = Math.min(1, Math.sqrt((added + removed) / biggest));
  const addedEnd = ((added / (added + removed)) * length * 100).toFixed(2);
  const end = (length * 100).toFixed(2);
  const green = 'hsl(var(--success) / 0.75)';
  const red = 'hsl(var(--danger) / 0.75)';
  return `linear-gradient(${direction}, ${green} 0%, ${green} ${addedEnd}%, ${red} ${addedEnd}%, ${red} ${end}%, transparent ${end}%)`;
}

/** The most lines any file of the list changed, for scaling `sizeGradient`; counts not in yet are left out. */
export function biggestChange(files: ReadonlyArray<Pick<Wire.FileChangeDto, 'added' | 'removed'>>): number {
  return files.reduce((most, file) => Math.max(most, (file.added ?? 0) + (file.removed ?? 0)), 0);
}
