import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import {
  planOnDisk,
  planRevision,
  readableDisk,
  readableSide,
  referenceTitle,
  selectionFor,
  sourceKey,
  type RevealContext,
} from '../reference';

const context = (overrides: Partial<RevealContext> = {}): RevealContext => ({
  snapshotId: 's2',
  headKind: 'commit',
  paths: new Set(['src/a.rs', 'src/b.rs']),
  ...overrides,
});

const snapshotTarget = (overrides: Partial<Extract<Wire.RevisionTargetDto, { at: 'inSnapshot' }>> = {}): Wire.RevisionTargetDto => ({
  at: 'inSnapshot',
  snapshotId: 's2',
  side: 'head',
  path: 'src/a.rs',
  ...overrides,
});

describe('where a reference to a version the review read opens', () => {
  it('is the column of the round on screen, on the side named', () => {
    expect(planRevision(snapshotTarget(), { first: 11, last: 12 }, context())).toEqual({
      kind: 'column',
      path: 'src/a.rs',
      side: 'head',
      lines: { first: 11, last: 12 },
    });
    expect(planRevision(snapshotTarget({ side: 'base' }), null, context())).toMatchObject({ kind: 'column', side: 'base', lines: null });
  });

  it('is a read-only column when the round is an earlier one', () => {
    expect(planRevision(snapshotTarget({ snapshotId: 's1', side: 'base' }), { first: 3, last: 3 }, context())).toEqual({
      kind: 'reference',
      source: { kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' },
      lines: { first: 3, last: 3 },
    });
  });

  it('is a read-only column when the filter hides the file, though the round is on screen', () => {
    expect(planRevision(snapshotTarget({ path: 'docs/hidden.md' }), null, context())).toMatchObject({
      kind: 'reference',
      source: { kind: 'snapshot', snapshotId: 's2', path: 'docs/hidden.md' },
    });
  });

  it('is a read-only column for a file at another commit', () => {
    expect(planRevision({ at: 'atCommit', commit: 'd4e5f6a', path: 'src/a.rs' }, { first: 1, last: 4 }, context())).toEqual({
      kind: 'reference',
      source: { kind: 'commit', commit: 'd4e5f6a', path: 'src/a.rs' },
      lines: { first: 1, last: 4 },
    });
  });
});

describe('where a reference to a file on disk opens', () => {
  it('is the head side of its column when the head is the working tree', () => {
    expect(planOnDisk('src/b.rs', { first: 2, last: 5 }, context({ headKind: 'worktree' }))).toEqual({
      kind: 'column',
      path: 'src/b.rs',
      side: 'head',
      lines: { first: 2, last: 5 },
    });
  });

  it('is the disk itself when the head is a commit: the disk holds something the review does not show', () => {
    expect(planOnDisk('src/b.rs', null, context({ headKind: 'commit' }))).toEqual({
      kind: 'reference',
      source: { kind: 'disk', path: 'src/b.rs' },
      lines: null,
    });
    expect(planOnDisk('src/b.rs', null, context({ headKind: 'index' }))).toMatchObject({ kind: 'reference' });
  });

  it('is the disk when the working tree\'s file is not among the columns', () => {
    expect(planOnDisk('src/unchanged.rs', null, context({ headKind: 'worktree' }))).toMatchObject({
      kind: 'reference',
      source: { kind: 'disk', path: 'src/unchanged.rs' },
    });
  });
});

describe('the lines a column marks', () => {
  it('are the reference\'s, as a start and a count', () => {
    expect(selectionFor('a.rs', 'head', { first: 11, last: 12 })).toEqual({ path: 'a.rs', side: 'head', startLine: 11, lineCount: 2 });
    expect(selectionFor('a.rs', 'base', { first: 7, last: 7 })).toEqual({ path: 'a.rs', side: 'base', startLine: 7, lineCount: 1 });
  });

  it('are none for a reference to a whole file', () => {
    expect(selectionFor('a.rs', 'head', null)).toBeNull();
  });

  it('survive a reference written backwards or from line zero', () => {
    expect(selectionFor('a.rs', 'head', { first: 9, last: 4 })).toEqual({ path: 'a.rs', side: 'head', startLine: 4, lineCount: 6 });
    expect(selectionFor('a.rs', 'head', { first: 0, last: 2 })).toMatchObject({ startLine: 1, lineCount: 2 });
  });
});

describe('a read-only column\'s title and identity', () => {
  it('says which version it is', () => {
    expect(referenceTitle({ kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' })).toBe('a.rs at an earlier round (base)');
    expect(referenceTitle({ kind: 'commit', commit: 'd4e5f6a1b2c3', path: 'src/a.rs' })).toBe('a.rs at d4e5f6a');
    expect(referenceTitle({ kind: 'disk', path: 'src/a.rs' })).toBe('a.rs on disk');
  });

  it('differs for each version of the same file', () => {
    const keys = [
      sourceKey({ kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'a.rs' }),
      sourceKey({ kind: 'snapshot', snapshotId: 's1', side: 'head', path: 'a.rs' }),
      sourceKey({ kind: 'commit', commit: 'abc', path: 'a.rs' }),
      sourceKey({ kind: 'disk', path: 'a.rs' }),
    ];
    expect(new Set(keys).size).toBe(4);
  });
});

describe('the text a read-only column shows', () => {
  const side = (overrides: Partial<Wire.FileSideDto> = {}): Wire.FileSideDto => ({
    text: 'fn x() {}\n',
    binary: false,
    tooLarge: false,
    lossy: false,
    lfs: false,
    lineEnding: 'lf',
    lineCount: 1,
    size: 10,
    ...overrides,
  });

  it('is the text of a side', () => {
    expect(readableSide(side())).toEqual({ text: 'fn x() {}\n', message: null });
  });

  it('says why when there is none: no such side, binary, too large, unreadable', () => {
    expect(readableSide(null).message).toMatch(/didn't exist/);
    expect(readableSide(undefined).text).toBeNull();
    expect(readableSide(side({ binary: true, text: null })).message).toMatch(/binary/);
    expect(readableSide(side({ tooLarge: true, text: null })).message).toMatch(/too large/);
    expect(readableSide(side({ text: null })).message).toMatch(/couldn't be read/);
  });

  it('is the same for a file read from disk', () => {
    const file = (overrides: Partial<Wire.ExplorerFileDto> = {}): Wire.ExplorerFileDto => ({
      root: '/code',
      path: 'a.rs',
      text: 'x',
      lineCount: 1,
      sizeBytes: 1,
      language: 'rust',
      binary: false,
      tooLarge: false,
      ...overrides,
    });
    expect(readableDisk(file())).toEqual({ text: 'x', message: null });
    expect(readableDisk(file({ binary: true, text: null })).message).toMatch(/binary/);
    expect(readableDisk(file({ tooLarge: true, text: null })).message).toMatch(/too large/);
    expect(readableDisk(file({ text: null })).message).toMatch(/couldn't be read/);
  });
});
