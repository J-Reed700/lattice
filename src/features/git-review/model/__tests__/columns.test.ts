import { describe, expect, it } from 'vitest';

import {
  clampWidth,
  COLLAPSED_PX,
  columnWidth,
  defaultColumnPx,
  describeColumn,
  directoryOf,
  dividersBefore,
  DIVIDER_PX,
  indexAtOffset,
  lastIndex,
  layoutColumns,
  nextUnviewedIndex,
  orderColumns,
  stepIndex,
  type ColumnFile,
} from '../columns';

const file = (path: string, over: Partial<ColumnFile> = {}): ColumnFile => ({
  path,
  added: 1,
  removed: 1,
  openDiscussions: 0,
  viewed: 'no',
  ...over,
});
const paths = (files: readonly ColumnFile[]) => files.map((each) => each.path);

describe('orderColumns', () => {
  it('keeps the backend’s order for the tree', () => {
    const files = [file('b'), file('a'), file('c')];
    expect(paths(orderColumns(files, 'tree'))).toEqual(['b', 'a', 'c']);
    expect(orderColumns(files, 'tree')).not.toBe(files);
  });

  it('puts the most changed lines first and files not counted yet last, each in the backend’s order among equals', () => {
    const files = [
      file('small', { added: 1, removed: 1 }),
      file('uncounted-a', { added: null, removed: null }),
      file('big', { added: 40, removed: 2 }),
      file('same-as-small', { added: 2, removed: 0 }),
      file('half-counted', { added: 5, removed: null }),
      file('uncounted-b', { added: null, removed: null }),
    ];
    expect(paths(orderColumns(files, 'largest'))).toEqual([
      'big',
      'small',
      'same-as-small',
      'uncounted-a',
      'half-counted',
      'uncounted-b',
    ]);
  });

  it('puts the files with the most open discussions first', () => {
    const files = [file('a'), file('b', { openDiscussions: 2 }), file('c', { openDiscussions: 5 }), file('d', { openDiscussions: 2 })];
    expect(paths(orderColumns(files, 'discussions'))).toEqual(['c', 'b', 'd', 'a']);
  });

  it('leaves the tree order alone while no file has an open discussion', () => {
    const files = [file('b'), file('a'), file('c')];
    expect(paths(orderColumns(files, 'discussions'))).toEqual(['b', 'a', 'c']);
  });

  it('puts the files not viewed first, those changed since viewed among them', () => {
    const files = [
      file('seen', { viewed: 'yes' }),
      file('new'),
      file('changed', { viewed: 'changedSince' }),
      file('seen-too', { viewed: 'yes' }),
      file('new-too'),
    ];
    expect(paths(orderColumns(files, 'unviewed'))).toEqual(['new', 'changed', 'new-too', 'seen', 'seen-too']);
  });

  it('leaves the files it was given as they were', () => {
    const files = [file('b', { openDiscussions: 1 }), file('a', { openDiscussions: 2 })];
    orderColumns(files, 'discussions');
    expect(paths(files)).toEqual(['b', 'a']);
  });
});

describe('widths', () => {
  it('is the reader’s own width for a column when it has one, else the default', () => {
    const own = { 'a.rs': 900, 'huge.rs': 9000 };
    expect(columnWidth(own, 'a.rs', 760)).toBe(900);
    expect(columnWidth(own, 'b.rs', 760)).toBe(760);
    expect(columnWidth(own, 'huge.rs', 760)).toBe(2400);
    expect(columnWidth(undefined, 'a.rs', 760)).toBe(760);
  });

  it('clamps to 420–2,400 px', () => {
    expect(clampWidth(100)).toBe(420);
    expect(clampWidth(900.4)).toBe(900);
    expect(clampWidth(9000)).toBe(2400);
  });

  it('is the chosen pixels in a unified view and twice that in a split one', () => {
    expect(defaultColumnPx({ kind: 'px', px: 760 }, 'unified', 1500)).toBe(760);
    expect(defaultColumnPx({ kind: 'px', px: 760 }, 'split', 1500)).toBe(1520);
    expect(defaultColumnPx({ kind: 'px', px: 1500 }, 'split', 1500)).toBe(2400);
    expect(defaultColumnPx({ kind: 'px', px: 100 }, 'unified', 1500)).toBe(420);
  });

  it('divides the strip’s width between 1, 2 or 3 columns when fitting, in either view', () => {
    expect(defaultColumnPx({ kind: 'fit', across: 1 }, 'unified', 1500)).toBe(1500);
    expect(defaultColumnPx({ kind: 'fit', across: 2 }, 'split', 1500)).toBe(750);
    expect(defaultColumnPx({ kind: 'fit', across: 3 }, 'unified', 1500)).toBe(500);
    // A strip too narrow for that many columns still gets columns of the smallest width.
    expect(defaultColumnPx({ kind: 'fit', across: 3 }, 'unified', 900)).toBe(420);
    expect(defaultColumnPx({ kind: 'fit', across: 1 }, 'unified', 0)).toBe(420);
  });
});

describe('layoutColumns', () => {
  const layout = (collapsed: string[] = [], dividers = [false, true, false]) =>
    layoutColumns({
      paths: ['a', 'b', 'c'],
      widthOf: (path) => (path === 'c' ? 500 : 760),
      isCollapsed: (path) => collapsed.includes(path),
      dividers,
    });

  it('puts each slot where the one before ends, with a divider in front of the slot that has one', () => {
    const { widths, sizes, offsets, total } = layout();
    expect(widths).toEqual([760, 760, 500]);
    expect(sizes).toEqual([760, 760 + DIVIDER_PX, 500]);
    expect(offsets).toEqual([0, 760, 760 + 760 + DIVIDER_PX]);
    expect(total).toBe(760 + 760 + DIVIDER_PX + 500);
  });

  it('makes a collapsed column 36 px wide, whatever its width', () => {
    const { widths, offsets, total } = layout(['b']);
    expect(widths).toEqual([760, COLLAPSED_PX, 500]);
    expect(offsets).toEqual([0, 760, 760 + COLLAPSED_PX + DIVIDER_PX]);
    expect(total).toBe(760 + COLLAPSED_PX + DIVIDER_PX + 500);
  });

  it('has no divider for a column that has no flag, and none at all for no columns', () => {
    expect(layout([], []).dividers).toEqual([false, false, false]);
    const empty = layoutColumns({ paths: [], widthOf: () => 1, isCollapsed: () => false, dividers: [] });
    expect(empty).toEqual({ widths: [], dividers: [], sizes: [], offsets: [], total: 0 });
  });
});

describe('dividers', () => {
  it('names the directory a path sits in', () => {
    expect(directoryOf('src/features/a.ts')).toBe('src/features');
    expect(directoryOf('README.md')).toBe('');
  });

  it('starts one where a column’s directory is not the one before it, and never before the first', () => {
    expect(dividersBefore(['src/a.ts', 'src/b.ts', 'src/ui/c.ts', 'src/ui/d.ts', 'README.md', 'docs/e.md'])).toEqual([
      false,
      false,
      true,
      false,
      true,
      true,
    ]);
    expect(dividersBefore([])).toEqual([]);
  });
});

describe('moving between columns', () => {
  it('steps one column and stops at the ends', () => {
    expect(stepIndex(2, 1, 5)).toBe(3);
    expect(stepIndex(2, -1, 5)).toBe(1);
    expect(stepIndex(4, 1, 5)).toBe(4);
    expect(stepIndex(0, -1, 5)).toBe(0);
    expect(stepIndex(0, 1, 0)).toBe(0);
  });

  it('knows the last column', () => {
    expect(lastIndex(14)).toBe(13);
    expect(lastIndex(0)).toBe(0);
  });

  it('finds the next column not yet viewed after one, without wrapping', () => {
    const files = [
      { viewed: 'yes' as const },
      { viewed: 'no' as const },
      { viewed: 'yes' as const },
      { viewed: 'changedSince' as const },
      { viewed: 'yes' as const },
    ];
    expect(nextUnviewedIndex(files, 0)).toBe(1);
    expect(nextUnviewedIndex(files, 1)).toBe(3);
    expect(nextUnviewedIndex(files, 3)).toBeNull();
    expect(nextUnviewedIndex(files, 4)).toBeNull();
    expect(nextUnviewedIndex([], 0)).toBeNull();
  });

  it('finds the column whose start is nearest a position along the strip', () => {
    const offsets = [0, 760, 1542, 2302];
    expect(indexAtOffset(offsets, 0)).toBe(0);
    expect(indexAtOffset(offsets, 300)).toBe(0);
    expect(indexAtOffset(offsets, 400)).toBe(1);
    expect(indexAtOffset(offsets, 760)).toBe(1);
    expect(indexAtOffset(offsets, 1500)).toBe(2);
    expect(indexAtOffset(offsets, 9999)).toBe(3);
    expect(indexAtOffset(offsets, -50)).toBe(0);
    expect(indexAtOffset([], 100)).toBe(0);
  });
});

describe('describeColumn', () => {
  it('says which column, in what state, out of how many', () => {
    expect(describeColumn({ path: 'src/a.rs', status: 'modified' }, 2, 14)).toBe('src/a.rs, modified, 3 of 14');
    expect(describeColumn({ path: 'a.rs', status: 'type_changed' }, 0, 1)).toBe('a.rs, type changed, 1 of 1');
  });
});
