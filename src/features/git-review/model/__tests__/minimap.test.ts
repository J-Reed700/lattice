import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { biggestChange, MINIMAP_CELLS, minimapCells, minimapGradient, sizeGradient } from '../minimap';

const change = (oldStart: number, oldCount: number, newStart: number, newCount: number): Wire.LineChangeDto => ({
  old: { start: oldStart, count: oldCount },
  new: { start: newStart, count: newCount },
  inline: [],
});

describe('minimapCells', () => {
  it('has a cell for each part of the file, and none of them changed for a file that did not', () => {
    const cells = minimapCells([], 100);
    expect(cells).toHaveLength(MINIMAP_CELLS);
    expect(cells.every((cell) => cell.added === 0 && cell.removed === 0)).toBe(true);
  });

  it('puts an added run where its lines are in the file', () => {
    // Lines 1–10 of 280: the first cell of 28 holds all of them.
    const cells = minimapCells([change(1, 0, 1, 10)], 280);
    expect(cells[0]?.added).toBeGreaterThan(0.9);
    expect(cells[1]?.added).toBe(0);
    expect(cells.slice(1).every((cell) => cell.added === 0)).toBe(true);
  });

  it('puts removed lines at the place they were taken from', () => {
    const cells = minimapCells([change(140, 3, 140, 0)], 280);
    const at = Math.floor((139 / 280) * MINIMAP_CELLS);
    expect(cells[at]?.removed).toBeGreaterThan(0);
    expect(cells[at]?.added).toBe(0);
  });

  it('shows even a one-line change in a long file', () => {
    const cells = minimapCells([change(500, 1, 500, 1)], 5000);
    const marked = cells.filter((cell) => cell.added > 0);
    expect(marked).toHaveLength(1);
    expect(marked[0]?.added).toBeGreaterThanOrEqual(0.4);
  });

  it('keeps a change past the end of a short count inside the last cell', () => {
    const cells = minimapCells([change(99, 0, 99, 5)], 10);
    expect(cells).toHaveLength(MINIMAP_CELLS);
    expect(cells[MINIMAP_CELLS - 1]?.added).toBeGreaterThan(0);
  });
});

describe('minimapGradient', () => {
  it('is nothing for a file with no changes to show', () => {
    expect(minimapGradient(minimapCells([], 10))).toBe('none');
  });

  it('is one band for each run of cells of one colour, in the change colours', () => {
    const cells = [
      { added: 1, removed: 0 },
      { added: 1, removed: 0 },
      { added: 0, removed: 0 },
      { added: 0, removed: 1 },
    ];
    const gradient = minimapGradient(cells);
    expect(gradient.startsWith('linear-gradient(to right, ')).toBe(true);
    expect(gradient).toContain('hsl(var(--success) / 0.90) 0.00%, hsl(var(--success) / 0.90) 50.00%');
    expect(gradient).toContain('transparent 50.00%, transparent 75.00%');
    expect(gradient).toContain('hsl(var(--danger) / 0.90) 75.00%, hsl(var(--danger) / 0.90) 100.00%');
  });

  it('draws a cell that holds both in the accent', () => {
    expect(minimapGradient([{ added: 1, removed: 1 }])).toContain('hsl(var(--accent) / 0.90)');
  });

  it('can run down the strip as well as along it', () => {
    expect(minimapGradient([{ added: 1, removed: 0 }], 'to bottom').startsWith('linear-gradient(to bottom, ')).toBe(true);
  });
});

describe('sizeGradient', () => {
  it('is nothing until the counts are in, and for a file with no changed lines', () => {
    expect(sizeGradient(null, 4, 100)).toBe('none');
    expect(sizeGradient(4, null, 100)).toBe('none');
    expect(sizeGradient(0, 0, 100)).toBe('none');
    expect(sizeGradient(3, 1, 0)).toBe('none');
  });

  it('is as long as the change is against the biggest, by its square root, added first', () => {
    // 25 of 100 lines: half the bar; 20 added and 5 removed.
    const gradient = sizeGradient(20, 5, 100);
    expect(gradient).toContain('hsl(var(--success) / 0.75) 40.00%');
    expect(gradient).toContain('hsl(var(--danger) / 0.75) 50.00%');
    expect(gradient).toContain('transparent 50.00%');
  });

  it('never runs past the whole bar', () => {
    expect(sizeGradient(500, 500, 100)).toContain('transparent 100.00%');
  });
});

describe('biggestChange', () => {
  it('is the most lines any file changed, leaving out counts not in yet', () => {
    expect(
      biggestChange([
        { added: 3, removed: 4 },
        { added: null, removed: null },
        { added: 10, removed: 1 },
      ]),
    ).toBe(11);
    expect(biggestChange([])).toBe(0);
  });
});
