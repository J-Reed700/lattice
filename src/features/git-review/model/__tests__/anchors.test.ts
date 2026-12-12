import { describe, expect, it } from 'vitest';

import { pickedToSelection, sameRange, selectedRange, type LineCounts } from '../anchors';

const counts: LineCounts = { base: 20, head: 30 };
const lines = (startLine: number, endLine: number) => ({ startLine, endLine });

describe('pickedToSelection in an editor of one version', () => {
  it('is that version’s lines, whichever pane of a split view it was', () => {
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'base', range: lines(3, 5) }, counts)).toEqual({
      path: 'a.rs',
      side: 'base',
      startLine: 3,
      lineCount: 3,
    });
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'head', range: lines(7, 7) }, counts)).toEqual({
      path: 'a.rs',
      side: 'head',
      startLine: 7,
      lineCount: 1,
    });
  });

  it('keeps the lines inside the file of that version', () => {
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'base', range: lines(18, 40) }, counts)).toMatchObject({
      startLine: 18,
      lineCount: 3,
    });
    // The head has 30 lines, the base 20: the same pick means different lines on each side.
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'head', range: lines(18, 40) }, counts)).toMatchObject({
      startLine: 18,
      lineCount: 13,
    });
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'head', range: lines(-3, 2) }, counts)).toMatchObject({
      startLine: 1,
      lineCount: 2,
    });
  });

  it('is no selection when none of the pick is in the file, such as the empty line after a final line break', () => {
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'base', range: lines(21, 21) }, counts)).toBeNull();
    expect(pickedToSelection('a.rs', { kind: 'editor', side: 'head', range: lines(5, 4) }, counts)).toBeNull();
    expect(pickedToSelection('empty.txt', { kind: 'editor', side: 'head', range: lines(1, 1) }, { base: 0, head: 0 })).toBeNull();
  });
});

describe('pickedToSelection in a unified view', () => {
  it('is the head’s lines for anything but removed lines', () => {
    expect(pickedToSelection('a.rs', { kind: 'unified', head: lines(10, 12), removed: null }, counts)).toEqual({
      path: 'a.rs',
      side: 'head',
      startLine: 10,
      lineCount: 3,
    });
  });

  it('is the base’s lines for removed ones', () => {
    expect(pickedToSelection('a.rs', { kind: 'unified', head: null, removed: lines(4, 6) }, counts)).toEqual({
      path: 'a.rs',
      side: 'base',
      startLine: 4,
      lineCount: 3,
    });
  });

  it('is the head’s lines, only, for a pick across both', () => {
    expect(pickedToSelection('a.rs', { kind: 'unified', head: lines(10, 12), removed: lines(4, 6) }, counts)).toEqual({
      path: 'a.rs',
      side: 'head',
      startLine: 10,
      lineCount: 3,
    });
    // Not the removed lines, even where the head's part has nothing inside the file.
    expect(pickedToSelection('a.rs', { kind: 'unified', head: lines(31, 33), removed: lines(4, 6) }, counts)).toBeNull();
  });

  it('clips removed lines to the base and the head’s to the head', () => {
    expect(pickedToSelection('a.rs', { kind: 'unified', head: null, removed: lines(19, 25) }, counts)).toMatchObject({
      side: 'base',
      startLine: 19,
      lineCount: 2,
    });
    expect(pickedToSelection('a.rs', { kind: 'unified', head: lines(29, 99), removed: null }, counts)).toMatchObject({
      side: 'head',
      startLine: 29,
      lineCount: 2,
    });
    expect(pickedToSelection('a.rs', { kind: 'unified', head: null, removed: null }, counts)).toBeNull();
  });
});

describe('selectedRange', () => {
  const selection = { path: 'a.rs', side: 'head' as const, startLine: 4, lineCount: 3 };

  it('is the lines of the side in the file, for painting them', () => {
    expect(selectedRange(selection, 'a.rs', 'head')).toEqual(lines(4, 6));
  });

  it('is nothing for another file, the other side or no selection', () => {
    expect(selectedRange(selection, 'b.rs', 'head')).toBeNull();
    expect(selectedRange(selection, 'a.rs', 'base')).toBeNull();
    expect(selectedRange(null, 'a.rs', 'head')).toBeNull();
  });
});

describe('sameRange', () => {
  it('compares the lines, and nothing with nothing', () => {
    expect(sameRange(lines(1, 2), lines(1, 2))).toBe(true);
    expect(sameRange(lines(1, 2), lines(1, 3))).toBe(false);
    expect(sameRange(lines(1, 2), null)).toBe(false);
    expect(sameRange(null, null)).toBe(true);
  });
});
