import { describe, expect, it } from 'vitest';

import type { CodeTangent } from '@/features/code-tangents';

import {
  lastTangentLine,
  revisionFor,
  stillOnTheLines,
  tangentNote,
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
