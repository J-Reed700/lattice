import { Chunk, diff as cmDiff, type Change } from '@codemirror/merge';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { logger } from '@/utils/logger';

import { changesToCm, makeOverride, withFinalNewline } from '../changesToCm';
import { backendLines, blockSpans, chunkSpans, docOf, levelBetween, lineDiff, type Spans } from './diffFixtures';

vi.mock('@/utils/logger', () => ({ logger: { warn: vi.fn() } }));

const span = (start: number, count: number) => ({ start, count });
const block = (old: [number, number], added: [number, number], inline: Wire.InlineEditDto[] = []): Wire.LineChangeDto => ({
  old: span(...old),
  new: span(...added),
  inline,
});
const diffOf = (...changes: Wire.LineChangeDto[]): Wire.TextDiffDto => ({
  changes,
  added: 0,
  removed: 0,
  whitespaceOnly: false,
});
const edit = (line: number, oldFrom: number, oldTo: number, newFrom = oldFrom, newTo = oldTo): Wire.InlineEditDto => ({
  oldLine: line,
  oldFrom,
  oldTo,
  newLine: line,
  newFrom,
  newTo,
});

/** A change as `[fromA, toA, fromB, toB]`. */
const shape = (changes: readonly Change[] | null) => changes?.map((change) => [change.fromA, change.toA, change.fromB, change.toB]);

/** The chunks a merge view builds for the backend's diff of two texts: what `MergeView` and `unifiedMergeView` start from. */
function drawn(oldText: string, newText: string, diff: Wire.TextDiffDto = lineDiff(oldText, newText)) {
  const a = docOf(oldText);
  const b = docOf(newText);
  const chunks = Chunk.build(a, b, { override: makeOverride(diff, oldText, newText) });
  return { chunks, spans: chunkSpans(chunks, a, b), a, b };
}

beforeEach(() => {
  vi.mocked(logger.warn).mockClear();
});

describe('changesToCm: where the changes are', () => {
  it('draws a replacement from the first changed line to the end of the last one, leaving the terminators out', () => {
    expect(shape(changesToCm(diffOf(block([2, 1], [2, 1])), 'a\nb\nc\n', 'a\nX\nc\n'))).toEqual([[2, 3, 2, 3]]);
    expect(shape(changesToCm(diffOf(block([2, 2], [2, 1])), 'a\nb\nc\nd\n', 'a\nX\nd\n'))).toEqual([[2, 5, 2, 3]]);
  });

  it('draws an insertion and a deletion with the line break after the last line, whole when nothing would slide it', () => {
    expect(shape(changesToCm(diffOf(block([2, 0], [2, 1])), 'a\nc\n', 'a\nb\nc\n'))).toEqual([[2, 2, 2, 4]]);
    expect(shape(changesToCm(diffOf(block([2, 1], [2, 0])), 'a\nb\nc\n', 'a\nc\n'))).toEqual([[2, 4, 2, 2]]);
    expect(shape(changesToCm(diffOf(block([1, 0], [1, 1])), 'b\n', 'a\nb\n'))).toEqual([[0, 0, 0, 2]]);
  });

  it('cuts an insertion or a deletion CodeMirror would slide into pieces of 3 characters, which it leaves alone and joins again', () => {
    expect(shape(changesToCm(diffOf(block([2, 0], [2, 1])), 'x\n  }\nz\n', 'x\n  }\n  }\nz\n'))).toEqual([
      [2, 2, 2, 5],
      [2, 2, 5, 6],
    ]);
    expect(shape(changesToCm(diffOf(block([2, 1], [2, 0])), 'x\n  }\n  }\nz\n', 'x\n  }\nz\n'))).toEqual([
      [2, 5, 2, 2],
      [5, 6, 2, 2],
    ]);
  });

  it('does not cut between the halves of an emoji', () => {
    // Four emoji are eight units and the line break a ninth: pieces of 2, 2, 2 and 3, not 3, 3 and 3 across a pair.
    const changes = changesToCm(diffOf(block([1, 0], [1, 1])), '😀😀😀😀\n', '😀😀😀😀\n😀😀😀😀\n');
    expect(shape(changes)).toEqual([
      [0, 0, 0, 2],
      [0, 0, 2, 4],
      [0, 0, 4, 6],
      [0, 0, 6, 9],
    ]);
  });

  it('counts offsets in UTF-16 units, so an emoji is two and a Chinese character is one', () => {
    const before = "const s = '日本語😀';\n";
    const after = "const s = '日本語🎉';\n";
    const changes = changesToCm(diffOf(block([1, 1], [1, 1], [edit(1, 14, 16)])), before, after);
    expect(shape(changes)).toEqual([[14, 16, 14, 16]]);
    expect(before.slice(14, 16)).toBe('😀');
    expect(after.slice(14, 16)).toBe('🎉');
    expect(shape(changesToCm(diffOf(block([1, 1], [1, 1], [edit(1, 13, 14)])), before, after))).toEqual([[13, 14, 13, 14]]);
  });

  it('maps an inline edit on a later line by that line’s start', () => {
    const changes = changesToCm(diffOf(block([1, 2], [1, 2], [edit(1, 0, 1), edit(2, 0, 1)])), 'one\ntwo\n', 'One\nTwo\n');
    expect(shape(changes)).toEqual([
      [0, 1, 0, 1],
      [4, 5, 4, 5],
    ]);
  });

  it('draws the block whole when a line pair has no inline edit, or an edit does not fit its line', () => {
    const before = 'one\ntwo\n';
    const after = 'One\nTwo\n';
    const whole = [[0, 7, 0, 7]];
    expect(shape(changesToCm(diffOf(block([1, 2], [1, 2], [edit(1, 0, 1)])), before, after))).toEqual(whole);
    expect(shape(changesToCm(diffOf(block([1, 2], [1, 2], [edit(1, 0, 9), edit(2, 0, 1)])), before, after))).toEqual(whole);
    expect(shape(changesToCm(diffOf(block([1, 2], [1, 2], [edit(1, 2, 3), edit(1, 0, 1), edit(2, 0, 1)])), before, after))).toEqual(whole);
    expect(shape(changesToCm(diffOf(block([1, 2], [1, 2], [edit(1, 1, 1), edit(2, 0, 1)])), before, after))).toEqual(whole);
    // Inline edits only pair up lines of equal counts.
    expect(shape(changesToCm(diffOf(block([1, 2], [1, 1], [edit(1, 0, 1)])), before, 'One\n'))).toEqual([[0, 7, 0, 3]]);
  });
});

describe('changesToCm: a diff that does not fit its texts', () => {
  const same = 'a\nb\nc\n';

  it('is refused, so the merge view draws its own', () => {
    expect(changesToCm(diffOf(block([5, 1], [5, 1])), 'a\nb\n', 'a\nb\n')).toBeNull();
    // Unchanged runs of different lengths, changes next to each other, a tail that is not the same length.
    expect(changesToCm(diffOf(block([2, 1], [3, 1])), same, same)).toBeNull();
    expect(changesToCm(diffOf(block([1, 1], [1, 1]), block([2, 1], [2, 1])), same, same)).toBeNull();
    expect(changesToCm(diffOf(), same, 'a\nb\n')).toBeNull();
    // A block that changes nothing, and spans that start before the first line.
    expect(changesToCm(diffOf(block([1, 0], [1, 0])), same, same)).toBeNull();
    expect(changesToCm(diffOf(block([0, 1], [0, 1])), same, same)).toBeNull();
  });

  it('accepts no changes between texts of the same lines', () => {
    expect(changesToCm(diffOf(), same, same)).toEqual([]);
    expect(changesToCm(diffOf(), 'a\nb\n', 'a\nb')).toEqual([]);
  });
});

describe('makeOverride', () => {
  const before = 'a\nb\nc\n';
  const after = 'a\nX\nc\n';
  const diff = diffOf(block([2, 1], [2, 1]));

  it('hands back the backend’s changes for the texts the diff was computed for', () => {
    expect(shape(makeOverride(diff, before, after)(before, after))).toEqual([[2, 3, 2, 3]]);
    expect(logger.warn).not.toHaveBeenCalled();
  });

  it('hands back a new array each time, because the package edits the one it gets', () => {
    const override = makeOverride(diff, before, after);
    (override(before, after) as Change[]).length = 0;
    expect(override(before, after)).toHaveLength(1);
  });

  it('falls back to the package’s own diff for other texts, and says so once', () => {
    const override = makeOverride(diff, before, after);
    expect(override('p\nq\n', 'p\nr\n')).toEqual(cmDiff('p\nq\n', 'p\nr\n', { scanLimit: 500 }));
    override('p\nq\n', 'p\nr\n');
    expect(logger.warn).toHaveBeenCalledTimes(1);
    // The texts it was made for still get the backend's diff afterwards.
    expect(shape(override(before, after))).toEqual([[2, 3, 2, 3]]);
  });

  it('falls back to the package’s own diff without a word when the view is being typed in, since it starts from a draft', () => {
    const override = makeOverride(diff, before, after, true);
    expect(override('p\nq\n', 'p\nr\n')).toEqual(cmDiff('p\nq\n', 'p\nr\n', { scanLimit: 500 }));
    override('p\nq\n', 'p\nr\n');
    expect(logger.warn).not.toHaveBeenCalled();
    // The texts it was made for still get the backend's diff.
    expect(shape(override(before, after))).toEqual([[2, 3, 2, 3]]);
  });

  it('falls back when the diff does not describe the texts it came with', () => {
    const override = makeOverride(diffOf(block([9, 1], [9, 1])), before, after);
    expect(override(before, after)).toEqual(cmDiff(before, after, { scanLimit: 500 }));
    expect(logger.warn).toHaveBeenCalledTimes(1);
  });
});

/** Texts whose lines the merge view must mark as the backend's diff does. */
const AGREE: Array<[string, string, string]> = [
  ['a line replaced', 'a\nb\nc\n', 'a\nX\nc\n'],
  ['lines replaced by fewer', 'a\nb\nc\nd\ne\n', 'a\nX\ne\n'],
  ['lines replaced by more', 'a\nb\ne\n', 'a\nX\nY\nZ\ne\n'],
  ['a line inserted', 'a\nc\n', 'a\nb\nc\n'],
  ['a line deleted', 'a\nb\nc\n', 'a\nc\n'],
  ['a line inserted first', 'b\n', 'a\nb\n'],
  ['a line deleted first', 'a\nb\n', 'b\n'],
  ['lines added at the end', 'a\n', 'a\nb\nc\n'],
  ['lines deleted at the end', 'a\nb\nc\n', 'a\n'],
  ['every line replaced', 'a\nb\n', 'x\ny\nz\n'],
  ['a file emptied', 'a\nb\n', ''],
  ['a file filled', '', 'a\nb\n'],
  ['no change', 'a\nb\n', 'a\nb\n'],
  // The line between two changes is one character: not close enough to be joined.
  ['two replacements around a closing brace', 'aaa\n}\nbbb\n', 'AAA\n}\nBBB\n'],
  ['a replacement, a brace, an insertion', 'aaa\n}\nb\n', 'AAA\n}\nnew\nb\n'],
  ['an insertion, a brace, a replacement', 'p\n}\naaa\n', 'p\nnew\n}\nAAA\n'],
  ['a deletion, a brace, a replacement', 'p\nold\n}\naaa\n', 'p\n}\nAAA\n'],
  ['an insertion after the existing equal line', 'x\n  }\nz\n', 'x\n  }\n  }\nz\n'],
  ['changes with CRLF kept as text', 'a\r\nb\r\n', 'a\r\nX\r\n'],
];

describe('the merge view draws the backend’s lines (design §4.2, §12.3)', () => {
  it.each(AGREE)('%s', (_name, before, after) => {
    const diff = lineDiff(before, after);
    const { spans, a, b } = drawn(before, after, diff);
    expect(spans).toEqual(blockSpans(diff));
    expect(levelBetween(spans, a.lines - 1, b.lines - 1, true)).toBe(true);
  });

  it('keeps an insertion where the backend put it when CodeMirror would slide it a line', () => {
    const { spans } = drawn('x\n  }\nz\n', 'x\n  }\n  }\nz\n', diffOf(block([2, 0], [2, 1])));
    expect(spans).toEqual([{ old: span(2, 0), new: span(2, 1) }]);
    const deletion = drawn('x\n  }\n  }\nz\n', 'x\n  }\nz\n', diffOf(block([2, 1], [2, 0])));
    expect(deletion.spans).toEqual([{ old: span(2, 1), new: span(2, 0) }]);
  });

  it('keeps an insertion or a deletion at the first line, where its first line begins the one after it', () => {
    const shorter = 'import os.path\nimport sys\n';
    const longer = 'import os\nimport os.path\nimport sys\n';
    expect(drawn(shorter, longer, diffOf(block([1, 0], [1, 1]))).spans).toEqual([{ old: span(1, 0), new: span(1, 1) }]);
    expect(drawn(longer, shorter, diffOf(block([1, 1], [1, 0]))).spans).toEqual([{ old: span(1, 1), new: span(1, 0) }]);
  });

  it('keeps inserted blank lines before a blank line, which a chunk would otherwise start a line late', () => {
    const { spans } = drawn('a\n\nb\n', 'a\n\nfoo\n\nb\n', diffOf(block([2, 0], [2, 2])));
    expect(spans).toEqual([{ old: span(2, 0), new: span(2, 2) }]);
  });

  it('draws inline edits as the lines they are in, and lets CodeMirror widen them to words', () => {
    const inline = drawn('let a = 1;\n', 'let a = 2;\n', diffOf(block([1, 1], [1, 1], [edit(1, 8, 9)])));
    expect(inline.spans).toEqual([{ old: span(1, 1), new: span(1, 1) }]);
    expect(shape(inline.chunks[0]!.changes)).toEqual([[8, 9, 8, 9]]);

    // An edit inside a word is drawn as the whole word, and the line is no different.
    const word = drawn('let foo = 1;\n', 'let fob = 1;\n', diffOf(block([1, 1], [1, 1], [edit(1, 6, 7)])));
    expect(word.spans).toEqual([{ old: span(1, 1), new: span(1, 1) }]);
    expect(shape(word.chunks[0]!.changes)).toEqual([[4, 7, 4, 7]]);

    // So is an edit inside a run of Chinese characters, and two edits under 3 characters apart are one.
    const cjk = drawn("s = '日本語';\n", "s = '日本話';\n", diffOf(block([1, 1], [1, 1], [edit(1, 7, 8)])));
    expect(shape(cjk.chunks[0]!.changes)).toEqual([[5, 8, 5, 8]]);
    const close = drawn('a.b\n', 'x.y\n', diffOf(block([1, 1], [1, 1], [edit(1, 0, 1), edit(1, 2, 3)])));
    expect(shape(close.chunks[0]!.changes)).toEqual([[0, 3, 0, 3]]);
  });

  it('keeps every line pair of an inline block in the one chunk', () => {
    const { spans } = drawn('one\ntwo\n', 'One\nTwo\n', diffOf(block([1, 2], [1, 2], [edit(1, 0, 1), edit(2, 0, 1)])));
    expect(spans).toEqual([{ old: span(1, 2), new: span(1, 2) }]);
  });

  it('joins changes a blank line apart, as chunks do for any diff', () => {
    // Nothing a diff can say separates them: the blank line is under 3 characters, so CodeMirror's own joins them too.
    const { spans } = drawn('aaa\n\nbbb\n', 'AAA\n\nBBB\n');
    expect(spans).toEqual([{ old: span(1, 3), new: span(1, 3) }]);
  });
});

describe('the ends of a file', () => {
  it('flags the last line of a file that gains its line break with the lines after it', () => {
    // `a` against `a\nb\n`: the text really differs in the first line's end, so both sides show line 1 as changed.
    const { spans, chunks } = drawn('a', 'a\nb\n');
    expect(shape(changesToCm(lineDiff('a', 'a\nb\n'), 'a', 'a\nb\n'))).toEqual([[1, 1, 1, 3]]);
    expect(chunks).toHaveLength(1);
    expect(spans).toEqual([{ old: span(1, 1), new: span(1, 2) }]);
  });

  it('flags the last line of a file that loses its line break with the lines it loses', () => {
    const { spans } = drawn('a\nb\n', 'a');
    expect(shape(changesToCm(lineDiff('a\nb\n', 'a'), 'a\nb\n', 'a'))).toEqual([[1, 3, 1, 1]]);
    expect(spans).toEqual([{ old: span(1, 2), new: span(1, 1) }]);
  });

  it('adds a last line to a file that never had a line break at its end, flagging the line it follows', () => {
    const { spans } = drawn('a\nb', 'a\nb\nc');
    expect(spans).toEqual([{ old: span(2, 1), new: span(2, 2) }]);
  });

  it('replaces the last line where neither text ends in a line break, exactly', () => {
    const { spans } = drawn('a\nb', 'a\nX');
    expect(spans).toEqual([{ old: span(2, 1), new: span(2, 1) }]);
  });

  it('draws nothing for a last line that differs only in its line break, as the backend does', () => {
    const { chunks } = drawn('a\nb\n', 'a\nb');
    expect(chunks).toEqual([]);
  });

  it('shows an empty last line against a new last line without a line break as the one replaced', () => {
    const { spans } = drawn('a\n', 'a\nb');
    expect(spans).toEqual([{ old: span(2, 1), new: span(2, 1) }]);
  });

  it('adds and deletes lines at the end of a file that ends in a line break, exactly', () => {
    expect(drawn('a\n', 'a\nb\n').spans).toEqual([{ old: span(2, 0), new: span(2, 1) }]);
    expect(drawn('a\nb\n', 'a\n').spans).toEqual([{ old: span(2, 1), new: span(2, 0) }]);
  });
});

/** The texts as the merge view is given them. */
function shown(before: string, after: string, diff: Wire.TextDiffDto) {
  return drawn(withFinalNewline(before), withFinalNewline(after), diff);
}

describe('texts with no final line break are drawn as the backend’s hunks (design §12.3)', () => {
  const ENDINGS: Array<[string, string, string]> = [
    ['a line added', 'a\nb', 'a\nb\nc'],
    ['a line deleted', 'a\nb\nc', 'a\nb'],
    ['a line added to a one-line file', 'a', 'a\nb'],
    ['the last line replaced', 'a\nb', 'a\nX'],
    ['a line break gained, which the backend does not count', 'a\nb', 'a\nb\n'],
    ['a line break lost', 'a\nb\n', 'a\nb'],
    ['a file filled', '', 'a'],
    ['a file emptied', 'a', ''],
    ['an earlier line changed', 'a\nb\nc', 'a\nX\nc'],
  ];

  it.each(ENDINGS)('%s', (_name, before, after) => {
    const diff = lineDiff(before, after);
    const { spans, a, b } = shown(before, after, diff);
    expect(spans).toEqual(blockSpans(diff));
    expect(levelBetween(spans, a.lines - 1, b.lines - 1, true)).toBe(true);
  });

  it('leaves a text that has its last line break, and an empty one, as they are', () => {
    expect(withFinalNewline('a\nb\n')).toBe('a\nb\n');
    expect(withFinalNewline('')).toBe('');
    expect(withFinalNewline('a\nb')).toBe('a\nb\n');
  });
});

// A seeded generator, so a failure names the texts that caused it.
function random(seed: number): () => number {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
  };
}

type Alphabet = 'unique' | 'repeating' | 'short';

/**
 * Two texts, the second the first edited in a few places. `unique` lines never
 * repeat, `repeating` ones do, and `short` ones are blank, one character or
 * long. Either text may end without a line break.
 */
function editedTexts(seed: number, alphabet: Alphabet): [string, string] {
  const next = random(seed);
  const int = (below: number) => Math.floor(next() * below);
  const pool = ['', '}', 'x', ')', ';', 'alpha();', 'beta();', 'gamma();'];
  let fresh = 0;
  const line = () => {
    if (alphabet === 'unique') return `statement_${String((fresh += 1)).padStart(3, '0')};`;
    if (alphabet === 'repeating') return ['alpha();', 'beta();', 'gamma();'][int(3)]!;
    return pool[int(pool.length)]!;
  };
  const lines = (count: number) => Array.from({ length: count }, line);
  const before = lines(int(14));
  const after = [...before];
  for (let edits = 1 + int(4); edits > 0; edits -= 1) after.splice(int(after.length + 1), int(4), ...lines(int(4)));
  const text = (all: string[]) => `${all.join('\n')}${all.length > 0 && int(4) > 0 ? '\n' : ''}`;
  return [text(before), text(after)];
}

describe.each([
  ['lines no other line repeats', 'unique'],
  ['lines that repeat, so a block can slide', 'repeating'],
] as const)('random edits of %s', (_name, alphabet) => {
  it('are drawn as the backend’s blocks, level on both sides', () => {
    for (let seed = 1; seed <= 300; seed += 1) {
      const [before, after] = editedTexts(seed, alphabet);
      const diff = lineDiff(before, after);
      const { spans, a, b } = shown(before, after, diff);
      const context = JSON.stringify({ seed, before, after });
      expect(spans, context).toEqual(blockSpans(diff));
      expect(levelBetween(spans, a.lines - 1, b.lines - 1, true), context).toBe(true);
    }
  });
});

/** A line of one character or none: what a closing brace or a blank line is. */
const isShort = (line: string | undefined) => line !== undefined && line.length <= 1;

/** Whether an insertion or a deletion has a short line right beside it: the hunks design §12.3 accepts to be drawn off. */
function besideShortLine(blocks: readonly Wire.LineChangeDto[], oldLines: string[]): boolean {
  return blocks.some(({ old, new: added }) => {
    if (old.count > 0 && added.count > 0) return false;
    return isShort(oldLines[old.start - 2]) || isShort(oldLines[old.start - 1 + old.count]);
  });
}

/** The hunks as chunks: two with exactly one empty line between them are one (design §12.3). */
function asChunks(blocks: readonly Wire.LineChangeDto[], oldLines: string[]): Spans[] {
  const chunks: Spans[] = [];
  for (const { old, new: added } of blocks) {
    const last = chunks.at(-1);
    const gap = last ? old.start - (last.old.start + last.old.count) : 0;
    if (last && gap === 1 && oldLines[last.old.start + last.old.count - 1] === '') {
      last.old = { start: last.old.start, count: old.start + old.count - last.old.start };
      last.new = { start: last.new.start, count: added.start + added.count - last.new.start };
    } else {
      chunks.push({ old: { ...old }, new: { ...added } });
    }
  }
  return chunks;
}

describe('random edits of blank, one-character and long lines', () => {
  it('are drawn as the backend’s hunks, joined across one empty line, wherever no short line is beside an insertion or deletion', () => {
    let checked = 0;
    for (let seed = 1; seed <= 600; seed += 1) {
      const [before, after] = editedTexts(seed, 'short');
      const diff = lineDiff(before, after);
      const { spans } = shown(before, after, diff);
      const context = JSON.stringify({ seed, before, after });
      if (besideShortLine(diff.changes, backendLines(before))) continue;
      checked += 1;
      expect(spans, context).toEqual(asChunks(diff.changes, backendLines(before)));
    }
    expect(checked).toBeGreaterThan(0);
  });
});
