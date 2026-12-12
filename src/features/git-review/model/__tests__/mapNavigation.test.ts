import { describe, expect, it } from 'vitest';

import { isLaidOut, nextTileVertically, type TileRect } from '../mapNavigation';

const tile = (path: string, top: number, left: number): TileRect => ({ path, top, left });

// Three columns: docs holds four tiles, so its second row is not full; src starts under a full-width heading.
const GRID = [
  tile('docs/a.md', 40, 0),
  tile('docs/b.md', 40, 200),
  tile('docs/c.md', 40, 400),
  tile('docs/d.md', 240, 0),
  tile('src/a.rs', 480, 0),
  tile('src/b.rs', 480, 200),
  tile('src/c.rs', 480, 400),
];

describe('nextTileVertically', () => {
  it('goes to the tile under, in the same column', () => {
    expect(nextTileVertically(GRID, 'docs/a.md', 1)).toBe('docs/d.md');
    expect(nextTileVertically(GRID, 'src/b.rs', -1)).toBe('docs/d.md');
  });

  it('crosses a directory heading to the nearest tile of the next directory', () => {
    // docs/d.md is the only tile of its row: the row below it starts the next directory.
    expect(nextTileVertically(GRID, 'docs/d.md', 1)).toBe('src/a.rs');
    expect(nextTileVertically(GRID, 'src/a.rs', -1)).toBe('docs/d.md');
  });

  it('lands on the tile nearest across when the row it moves to is shorter', () => {
    expect(nextTileVertically(GRID, 'docs/c.md', 1)).toBe('docs/d.md');
    expect(nextTileVertically(GRID, 'src/c.rs', -1)).toBe('docs/d.md');
  });

  it('is null where there is no row on that side', () => {
    expect(nextTileVertically(GRID, 'src/b.rs', 1)).toBeNull();
    expect(nextTileVertically(GRID, 'docs/b.md', -1)).toBeNull();
  });

  it('prefers the tile further left when two are as near', () => {
    const rects = [tile('from', 0, 100), tile('right', 100, 200), tile('left', 100, 0)];
    expect(nextTileVertically(rects, 'from', 1)).toBe('left');
    expect(nextTileVertically([...rects].reverse(), 'from', 1)).toBe('left');
  });

  it('counts tops within a pixel as one row', () => {
    const rects = [tile('from', 0, 0), tile('near', 100, 300), tile('level', 100.5, 10)];
    expect(nextTileVertically(rects, 'from', 1)).toBe('level');
    expect(nextTileVertically([tile('from', 0.5, 0), tile('beside', 0, 200)], 'from', 1)).toBeNull();
  });

  it('is null for a grid without a layout, where every tile is at the origin', () => {
    const flat = ['a', 'b', 'c'].map((path) => tile(path, 0, 0));
    expect(nextTileVertically(flat, 'b', 1)).toBeNull();
    expect(nextTileVertically(flat, 'b', -1)).toBeNull();
  });

  it('is null for a tile that is not there', () => {
    expect(nextTileVertically(GRID, 'missing', 1)).toBeNull();
  });
});

describe('isLaidOut', () => {
  it('is whether the tiles are in different places', () => {
    expect(isLaidOut(GRID)).toBe(true);
    expect(isLaidOut([tile('a', 0, 0), tile('b', 0, 200)])).toBe(true);
    expect(isLaidOut([tile('a', 40, 0), tile('b', 40, 0)])).toBe(false);
    expect(isLaidOut([tile('a', 0, 0)])).toBe(false);
    expect(isLaidOut([])).toBe(false);
  });
});
