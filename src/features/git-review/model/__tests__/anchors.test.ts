import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import {
  anchorToSelection,
  changeNear,
  headPositionOf,
  lastLineOf,
  otherSideLine,
  pickedToSelection,
  placeBlocks,
  quoteLines,
  sameRange,
  sameSelection,
  selectedRange,
  selectionToAnchor,
  textLines,
  type BlockAt,
  type BlockLayout,
  type LineCounts,
  type NoteInfo,
} from '../anchors';

const counts: LineCounts = { base: 20, head: 30 };
const lines = (startLine: number, endLine: number) => ({ startLine, endLine });

describe('headPositionOf', () => {
  // Old text "a\nb\nc\nd\n" (positions 0, 2, 4, 6) against a new text where "b\nc\n" became "B\n" and "x\n" came first.
  const chunks = [
    { fromA: 0, toA: 0, fromB: 0, toB: 2 },
    { fromA: 2, toA: 6, fromB: 4, toB: 6 },
  ];

  it('is where the lines that replaced a changed or removed line begin', () => {
    expect(headPositionOf(chunks, 2)).toBe(4);
    expect(headPositionOf(chunks, 4)).toBe(4);
  });

  it('moves an unchanged position by what the changes before it added or took away', () => {
    expect(headPositionOf(chunks, 0)).toBe(2);
    expect(headPositionOf(chunks, 6)).toBe(6);
    expect(headPositionOf([], 5)).toBe(5);
  });
});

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

// Discussions ---------------------------------------------------------------------

describe('anchors and selections', () => {
  const selection = { path: 'src/a.rs', side: 'base' as const, startLine: 4, lineCount: 3 };

  it('turn a pick into the anchor of a discussion on the round, and back', () => {
    const anchor = selectionToAnchor('s1', selection);
    expect(anchor).toEqual({ snapshotId: 's1', side: 'base', path: 'src/a.rs', startLine: 4, lineCount: 3 });
    expect(anchorToSelection(anchor)).toEqual(selection);
  });

  it('anchor a renamed file’s base lines under the name it had, and its head lines under the name it has', () => {
    const renamed = { ...selection, path: 'src/new.rs' };
    expect(selectionToAnchor('s1', renamed, 'src/old.rs').path).toBe('src/old.rs');
    expect(selectionToAnchor('s1', { ...renamed, side: 'head' }, 'src/old.rs').path).toBe('src/new.rs');
    expect(selectionToAnchor('s1', renamed, null).path).toBe('src/new.rs');
  });

  it('name where a run of lines ends, and when two picks are the same', () => {
    expect(lastLineOf(selection)).toBe(6);
    expect(lastLineOf({ startLine: 9, lineCount: 0 })).toBe(9);
    expect(sameSelection(selection, { ...selection })).toBe(true);
    expect(sameSelection(selection, { ...selection, side: 'head' })).toBe(false);
    expect(sameSelection(selection, null)).toBe(false);
    expect(sameSelection(null, null)).toBe(true);
  });
});

describe('textLines and quoteLines', () => {
  it('count lines as the backend does: a final line break starts no line', () => {
    expect(textLines('a\nb\n')).toEqual(['a', 'b']);
    expect(textLines('a\nb')).toEqual(['a', 'b']);
    expect(textLines('a\n\n')).toEqual(['a', '']);
    expect(textLines('')).toEqual([]);
    expect(textLines(null)).toEqual([]);
  });

  it('quote the lines a pick holds, as far as the text goes', () => {
    const text = 'one\ntwo\nthree\nfour\n';
    expect(quoteLines(text, 2, 2)).toEqual(['two', 'three']);
    expect(quoteLines(text, 4, 5)).toEqual(['four']);
    expect(quoteLines(text, 9, 1)).toEqual([]);
    expect(quoteLines(null, 1, 2)).toEqual([]);
  });
});

// Base: 1-2 same, 3 replaced by two lines, 4-7 same, 8-9 deleted, 10-11 same, (12 same).
// Head: 1-2 same, 3-4 new, 5-8 same, (9 follows the deletion) 9-10 same, 11 added, 12 same.
const DIFF: Wire.TextDiffDto = {
  changes: [
    { old: { start: 3, count: 1 }, new: { start: 3, count: 2 }, inline: [] },
    { old: { start: 8, count: 2 }, new: { start: 9, count: 0 }, inline: [] },
    { old: { start: 12, count: 0 }, new: { start: 11, count: 1 }, inline: [] },
  ],
  added: 3,
  removed: 3,
  whitespaceOnly: false,
};

describe('otherSideLine', () => {
  it('moves an unchanged base line by what the changes before it added and removed', () => {
    expect([1, 2, 4, 7, 10, 11, 12].map((line) => otherSideLine(DIFF, 'base', line))).toEqual([1, 2, 5, 8, 9, 10, 12]);
  });

  it('moves an unchanged head line the same way back', () => {
    expect([1, 2, 5, 8, 9, 10, 12].map((line) => otherSideLine(DIFF, 'head', line))).toEqual([1, 2, 4, 7, 10, 11, 12]);
  });

  it('has no counterpart for a line inside a change', () => {
    expect(otherSideLine(DIFF, 'base', 3)).toBeNull();
    expect(otherSideLine(DIFF, 'base', 8)).toBeNull();
    expect(otherSideLine(DIFF, 'base', 9)).toBeNull();
    expect(otherSideLine(DIFF, 'head', 3)).toBeNull();
    expect(otherSideLine(DIFF, 'head', 4)).toBeNull();
    expect(otherSideLine(DIFF, 'head', 11)).toBeNull();
  });

  it('is the line itself when nothing changed', () => {
    expect(otherSideLine({ changes: [], added: 0, removed: 0, whitespaceOnly: false }, 'head', 7)).toBe(7);
  });
});

describe('changeNear', () => {
  it('is the change that holds the line, as the lines it added or replaced', () => {
    expect(changeNear(DIFF, 4)).toEqual({ side: 'head', startLine: 3, lineCount: 2 });
    expect(changeNear(DIFF, 3)).toEqual({ side: 'head', startLine: 3, lineCount: 2 });
  });

  it('is the next change after a line that is in none, and as the lines it removed when it only removed', () => {
    expect(changeNear(DIFF, 6)).toEqual({ side: 'base', startLine: 8, lineCount: 2 });
    expect(changeNear(DIFF, 10)).toEqual({ side: 'head', startLine: 11, lineCount: 1 });
  });

  it('is the last change past the last line, and nothing for a diff without changes', () => {
    expect(changeNear(DIFF, 40)).toEqual({ side: 'head', startLine: 11, lineCount: 1 });
    expect(changeNear({ changes: [], added: 0, removed: 0, whitespaceOnly: false }, 1)).toBeNull();
  });

  it('reads a deleted file’s lines as the base’s', () => {
    const deleted: Wire.TextDiffDto = {
      changes: [{ old: { start: 1, count: 5 }, new: { start: 1, count: 0 }, inline: [] }],
      added: 0,
      removed: 5,
      whitespaceOnly: false,
    };
    expect(changeNear(deleted, 1, 'base')).toEqual({ side: 'base', startLine: 1, lineCount: 5 });
  });
});

describe('placeBlocks', () => {
  const note: NoteInfo = { tone: 'open', label: 'Discussion', count: 1, folded: false };
  const block = (key: string, side: 'base' | 'head', startLine: number, endLine = startLine, withNote: NoteInfo | null = note): BlockAt => ({
    key,
    side,
    startLine,
    endLine,
    note: withNote,
  });
  const unified: BlockLayout = { diff: DIFF, mode: 'unified', sided: null };
  const split: BlockLayout = { diff: DIFF, mode: 'split', sided: null };

  describe('in a unified view', () => {
    it('puts a head discussion under its last line and marks all its lines', () => {
      const placed = placeBlocks([block('d1', 'head', 5, 7)], unified);
      expect(placed.head).toEqual([{ key: 'd1', line: 7, above: false, ghost: false, marks: [5, 6, 7], note }]);
      expect(placed.base).toEqual([]);
    });

    it('puts a discussion on removed lines under those lines, above the line that follows them, with no marker', () => {
      const placed = placeBlocks([block('d2', 'base', 3), block('d3', 'base', 8, 9)], unified);
      expect(placed.head).toEqual([
        { key: 'd2', line: 3, above: true, ghost: false, marks: [], note },
        { key: 'd3', line: 9, above: true, ghost: false, marks: [], note },
      ]);
    });

    it('puts a discussion on unchanged base lines where those lines are in the head', () => {
      const placed = placeBlocks([block('d4', 'base', 4, 5)], unified);
      expect(placed.head).toEqual([{ key: 'd4', line: 6, above: false, ghost: false, marks: [5, 6], note }]);
    });

    it('draws nothing for a block with no line to be under', () => {
      expect(placeBlocks([block('d5', 'head', 3, 3)], { ...unified, sided: 'base' })).toEqual({ base: [], head: [] });
    });

    it('keeps the order blocks were given in, and gives a block with no note no marks', () => {
      const placed = placeBlocks([block('a', 'head', 6), block('composer', 'head', 6, 6, null)], unified);
      expect(placed.head.map((entry) => entry.key)).toEqual(['a', 'composer']);
      expect(placed.head[1]?.marks).toEqual([]);
    });
  });

  describe('in a split view', () => {
    it('puts each discussion in the pane of its side', () => {
      const placed = placeBlocks([block('h', 'head', 5), block('b', 'base', 9)], split);
      expect(placed.head.filter((entry) => !entry.ghost).map((entry) => [entry.key, entry.line])).toEqual([['h', 5]]);
      expect(placed.base.filter((entry) => !entry.ghost).map((entry) => [entry.key, entry.line])).toEqual([['b', 9]]);
    });

    it('puts a stand-in in the other pane for a block under an unchanged line, at that line’s counterpart', () => {
      const placed = placeBlocks([block('h', 'head', 6)], split);
      expect(placed.base).toEqual([{ key: 'h', line: 5, above: false, ghost: true, marks: [], note: null }]);
      const across = placeBlocks([block('b', 'base', 5)], split);
      expect(across.head).toEqual([{ key: 'b', line: 6, above: false, ghost: true, marks: [], note: null }]);
    });

    it('needs no stand-in under a changed line, where the panes are levelled by the change', () => {
      expect(placeBlocks([block('h', 'head', 3, 4)], split).base).toEqual([]);
      expect(placeBlocks([block('b', 'base', 9)], split).head).toEqual([]);
    });
  });

  describe('for an added or a deleted file', () => {
    it('puts a block in the one editor, and none for the version it does not have', () => {
      const added: BlockLayout = { diff: DIFF, mode: 'split', sided: 'head' };
      const placed = placeBlocks([block('h', 'head', 2), block('b', 'base', 2)], added);
      expect(placed.head.map((entry) => entry.key)).toEqual(['h']);
      expect(placed.base).toEqual([]);
      expect(placed.head[0]?.ghost).toBe(false);
    });
  });

  it('marks a very long discussion on its first lines only', () => {
    const placed = placeBlocks([block('long', 'head', 1, 1000)], { diff: { ...DIFF, changes: [] }, mode: 'unified', sided: null });
    expect(placed.head[0]?.line).toBe(1000);
    expect(placed.head[0]?.marks).toHaveLength(200);
    expect(placed.head[0]?.marks[0]).toBe(1);
  });
});
