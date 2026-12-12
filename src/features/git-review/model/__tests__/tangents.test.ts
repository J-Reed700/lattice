import { describe, expect, it } from 'vitest';

import type { CodeTangent, CodeTangentSummary } from '@/features/code-tangents';

import {
  lastTangentLine,
  revisionFor,
  stillOnTheLines,
  tangentNote,
  fileTangents,
  tangentCountOf,
  tangentCounts,
  tangentPreview,
  tangentSide,
  tangentsInRound,
  type RoundRevisions,
} from '../tangents';

const HEAD = 'h'.repeat(40);
const BASE = 'b'.repeat(40);
const WORKTREE: RoundRevisions = { headKind: 'worktree', headCommit: BASE, baseCommit: BASE };
const COMMITS: RoundRevisions = { headKind: 'commit', headCommit: HEAD, baseCommit: BASE };

const tangent = (id: string, over: Partial<CodeTangent['anchor']> = {}, rest: Partial<CodeTangent> = {}): CodeTangent => ({
  id,
  title: `Question ${id}`,
  updatedAt: 1,
  replies: 0,
  parentId: 'p',
  inherited: 1,
  anchor: {
    root: '/code/x',
    path: 'src/a.rs',
    startLine: 2,
    lineCount: 2,
    revision: null,
    excerpt: 'two\nthree',
    surface: 'review',
    reviewId: 'r1',
    ...over,
  },
  ...rest,
});

describe('revisionFor', () => {
  it('names the base by its commit, a commit head by its own, and the files on disk by nothing', () => {
    expect(revisionFor('base', COMMITS)).toBe(BASE);
    expect(revisionFor('head', COMMITS)).toBe(HEAD);
    expect(revisionFor('head', WORKTREE)).toBeNull();
    expect(revisionFor('head', { ...WORKTREE, headKind: 'index' })).toBeNull();
  });

  it('has none for the base of a round that has no base commit', () => {
    expect(revisionFor('base', { ...COMMITS, baseCommit: null })).toBeNull();
  });
});

describe('tangentSide', () => {
  it('puts a tangent on the files on disk on the head of a round that is of them', () => {
    expect(tangentSide(null, WORKTREE)).toBe('head');
  });

  it('puts a tangent about a commit on the side that commit is', () => {
    expect(tangentSide(HEAD, COMMITS)).toBe('head');
    expect(tangentSide(BASE, COMMITS)).toBe('base');
    // The head of an uncommitted comparison is not a commit, and the commit it reads from is the base.
    expect(tangentSide(BASE, WORKTREE)).toBe('base');
  });

  it('puts a tangent about some other version on neither side', () => {
    expect(tangentSide('c'.repeat(40), COMMITS)).toBeNull();
    // The files on disk are not what a commit head shows.
    expect(tangentSide(null, COMMITS)).toBeNull();
  });
});

describe('stillOnTheLines', () => {
  it('is true for the same words however they are spaced', () => {
    expect(stillOnTheLines('two\nthree', ['  two', 'three  '])).toBe(true);
    expect(stillOnTheLines('two\r\nthree', ['two', '', 'three'])).toBe(true);
  });

  it('is true when one is the start of the other, since the excerpt a tangent keeps can be cut short', () => {
    expect(stillOnTheLines('two', ['two', 'three'])).toBe(true);
    expect(stillOnTheLines('two\nthree\nfour', ['two', 'three'])).toBe(true);
  });

  it('is false for other words, and true when there is nothing to compare', () => {
    expect(stillOnTheLines('two\nthree', ['x', 'y'])).toBe(false);
    expect(stillOnTheLines('', ['x'])).toBe(true);
  });
});

describe('tangentsInRound', () => {
  const texts = { base: 'one\ntwo\nthree\n', head: 'one\ntwo\nthree\nfour\n' };

  it('keeps those asked about a side of the round, in the order of their lines, with the side', () => {
    const a = tangent('a', { startLine: 3, lineCount: 1, excerpt: 'three' });
    const b = tangent('b', { startLine: 1, lineCount: 1, excerpt: 'one' });
    const other = tangent('c', { revision: 'c'.repeat(40) });
    const onBase = tangent('d', { revision: BASE, startLine: 2, lineCount: 1, excerpt: 'two' });
    expect(tangentsInRound([a, b, other, onBase], WORKTREE, texts).map(({ tangent: t, side }) => [t.id, side])).toEqual([
      ['b', 'head'],
      ['d', 'base'],
      ['a', 'head'],
    ]);
  });

  it('drops a tangent on the files on disk whose lines no longer read as they did', () => {
    const moved = tangent('m', { startLine: 1, lineCount: 1, excerpt: 'something else' });
    expect(tangentsInRound([moved], WORKTREE, texts)).toEqual([]);
  });

  it('does not doubt a tangent on a commit, whose lines cannot move', () => {
    const asked = tangent('x', { revision: HEAD, excerpt: 'unrelated' });
    expect(tangentsInRound([asked], COMMITS, texts)).toHaveLength(1);
  });

  it('does not doubt one before the text has been read', () => {
    expect(tangentsInRound([tangent('x')], WORKTREE, { base: null, head: null })).toHaveLength(1);
  });
});

describe('fileTangents', () => {
  const texts = { base: null, head: null };

  it('draws a renamed file’s old lines from the tangents under the name it had, and its new lines from those under its name', () => {
    const onNewHead = tangent('n', { path: 'src/new.rs', revision: HEAD });
    const onNewBase = tangent('nb', { path: 'src/new.rs', revision: BASE });
    const onOldBase = tangent('o', { path: 'src/old.rs', revision: BASE });
    const onOldHead = tangent('oh', { path: 'src/old.rs', revision: HEAD });
    const placed = fileTangents({ oldPath: 'src/old.rs' }, { path: [onNewHead, onNewBase], oldPath: [onOldBase, onOldHead] }, COMMITS, texts);
    expect(placed.map(({ tangent: t, side }) => [t.id, side])).toEqual([
      ['n', 'head'],
      ['o', 'base'],
    ]);
  });

  it('draws every side from the one name of a file that kept it', () => {
    const placed = fileTangents({ oldPath: null }, { path: [tangent('h', { revision: HEAD }), tangent('b', { revision: BASE })], oldPath: [] }, COMMITS, texts);
    expect(placed.map(({ side }) => side).sort()).toEqual(['base', 'head']);
  });
});

describe('tangentCounts', () => {
  const rows = (...found: Array<[path: string, revision: string | null, count: number]>): CodeTangentSummary[] =>
    found.map(([path, revision, count]) => ({ path, revision, count }));

  const file = (path: string, oldPath: string | null = null) => ({ path, oldPath });

  it('counts the tangents on the files on disk for a round whose head is them', () => {
    const counts = tangentCounts(rows(['src/a.rs', null, 2], ['src/a.rs', HEAD, 4], ['src/b.rs', HEAD, 1]), WORKTREE);
    expect(tangentCountOf(counts, file('src/a.rs'))).toBe(2);
    expect(counts.has('src/b.rs')).toBe(false);
  });

  it('counts those about the head commit of a commit round, and ignores other commits and the files on disk', () => {
    const counts = tangentCounts(rows(['src/a.rs', HEAD, 3], ['src/a.rs', 'c'.repeat(40), 5], ['src/a.rs', null, 7], ['src/b.rs', null, 1]), COMMITS);
    expect([...counts]).toEqual([['src/a.rs', { base: 0, head: 3 }]]);
  });

  it('counts those about the base commit too', () => {
    const counts = tangentCounts(rows(['src/a.rs', BASE, 2], ['src/b.rs', HEAD, 1]), COMMITS);
    expect(tangentCountOf(counts, file('src/a.rs'))).toBe(2);
    expect(tangentCountOf(counts, file('src/b.rs'))).toBe(1);
  });

  it('counts every version when there is no round', () => {
    const counts = tangentCounts(rows(['src/a.rs', null, 2], ['src/a.rs', 'c'.repeat(40), 1], ['src/b.rs', HEAD, 4]), undefined);
    expect(tangentCountOf(counts, file('src/a.rs'))).toBe(3);
    expect(tangentCountOf(counts, file('src/b.rs'))).toBe(4);
  });

  it('adds up the rows of one file that belong in the round', () => {
    const counts = tangentCounts(rows(['src/a.rs', HEAD, 2], ['src/a.rs', BASE, 3], ['src/a.rs', 'c'.repeat(40), 9]), COMMITS);
    expect(tangentCountOf(counts, file('src/a.rs'))).toBe(5);
  });

  it('counts a renamed file’s old lines under the name it had, and its new lines under its name', () => {
    const counts = tangentCounts(rows(['src/new.rs', HEAD, 2], ['src/new.rs', BASE, 7], ['src/old.rs', BASE, 3], ['src/old.rs', HEAD, 5]), COMMITS);
    expect(tangentCountOf(counts, file('src/new.rs', 'src/old.rs'))).toBe(5);
  });

  it('has nothing for no rows', () => {
    expect(tangentCounts([], COMMITS).size).toBe(0);
    expect(tangentCounts([], undefined).size).toBe(0);
  });
});

describe('what a tangent says', () => {
  it('ends on the last of its lines', () => {
    expect(lastTangentLine(tangent('x', { startLine: 5, lineCount: 3 }))).toBe(7);
  });

  it('previews its title and how far the conversation has gone', () => {
    expect(tangentPreview(tangent('x'))).toBe('Question x');
    expect(tangentPreview(tangent('x', {}, { replies: 1 }))).toBe('Question x · 1 reply');
    expect(tangentPreview(tangent('x', {}, { replies: 3 }))).toBe('Question x · 3 replies');
  });

  it('marks its lines as a tangent, with at least one reply’s worth of count, and tells what pressing does', () => {
    expect(tangentNote(tangent('x'), true)).toEqual({
      tone: 'tangent',
      count: 1,
      folded: true,
      label: 'Tangent, Question x. Press to show it.',
      preview: 'Question x',
    });
    expect(tangentNote(tangent('x', {}, { replies: 2 }), false)).toMatchObject({ count: 2, folded: false });
    expect(tangentNote(tangent('x'), false).label).toMatch(/Press to fold it\.$/);
  });
});
