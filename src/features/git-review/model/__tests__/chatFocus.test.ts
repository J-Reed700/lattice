import { describe, expect, it } from 'vitest';

import { describeLines, fileName, gitReviewFocus, selectionLabel, selectionOf } from '../chatFocus';
import { EMPTY_FILTER } from '../filter';

import type { Filter } from '../filter';

const base = {
  reviewId: 'r1',
  snapshotId: 's1',
  focusedPath: null,
  selection: null,
  visiblePaths: [] as string[],
  filter: null as Filter | null,
};

describe('the focus a turn carries', () => {
  it('is nothing when the reader is nowhere in particular', () => {
    expect(gitReviewFocus(base)).toBeNull();
  });

  it('names the column in focus, with no side or lines until some are picked', () => {
    expect(gitReviewFocus({ ...base, focusedPath: 'src/a.rs', visiblePaths: ['src/a.rs', 'src/b.rs'] })).toEqual({
      reviewId: 'r1',
      snapshotId: 's1',
      path: 'src/a.rs',
      side: null,
      selection: null,
      visiblePaths: ['src/a.rs', 'src/b.rs'],
    });
  });

  it('carries the lines picked as a start and a count, on their side', () => {
    const focus = gitReviewFocus({
      ...base,
      focusedPath: 'src/a.rs',
      selection: { path: 'src/a.rs', side: 'base', startLine: 11, lineCount: 2 },
      visiblePaths: ['src/a.rs'],
    });
    expect(focus).toMatchObject({ path: 'src/a.rs', side: 'base', selection: { start: 11, count: 2 } });
  });

  it('keeps the selection\'s own file when the reader has focused another column since', () => {
    const focus = gitReviewFocus({
      ...base,
      focusedPath: 'src/b.rs',
      selection: { path: 'src/a.rs', side: 'head', startLine: 3, lineCount: 1 },
      visiblePaths: ['src/a.rs', 'src/b.rs'],
    });
    expect(focus).toMatchObject({ path: 'src/a.rs', side: 'head', selection: { start: 3, count: 1 } });
  });

  it('lists the focused column when none was published as on screen, and no path twice', () => {
    expect(gitReviewFocus({ ...base, focusedPath: 'a.rs' })?.visiblePaths).toEqual(['a.rs']);
    expect(gitReviewFocus({ ...base, focusedPath: 'a.rs', visiblePaths: ['a.rs', 'a.rs', 'b.rs'] })?.visiblePaths).toEqual(['a.rs', 'b.rs']);
  });

  it('carries the filter the reader set, so the model sees the files they see', () => {
    const quiet = { ...EMPTY_FILTER, hideGenerated: true };
    expect(gitReviewFocus({ ...base, focusedPath: 'a.rs', filter: quiet })).toMatchObject({ filter: quiet });
  });

  it('leaves out a filter that hides nothing, and has no focus to send for one alone', () => {
    expect(gitReviewFocus({ ...base, focusedPath: 'a.rs', filter: EMPTY_FILTER })).not.toHaveProperty('filter');
    expect(gitReviewFocus({ ...base, filter: EMPTY_FILTER })).toBeNull();
  });

  it('is sent for a filter alone: the model should not list files the reader has hidden', () => {
    const filter = { ...EMPTY_FILTER, pathText: 'src' };
    expect(gitReviewFocus({ ...base, filter })).toMatchObject({ path: null, visiblePaths: [], filter });
  });

  it('still says which columns are on screen when no column is in focus', () => {
    expect(gitReviewFocus({ ...base, visiblePaths: ['a.rs', 'b.rs'] })).toMatchObject({ path: null, visiblePaths: ['a.rs', 'b.rs'] });
  });
});

describe('what the strip asks the chat about', () => {
  it('becomes the store\'s selection', () => {
    expect(selectionOf({ path: 'a.rs', side: 'head', selection: { start: 4, count: 3 } })).toEqual({
      path: 'a.rs',
      side: 'head',
      startLine: 4,
      lineCount: 3,
    });
  });

  it('is no selection when no lines were picked', () => {
    expect(selectionOf({ path: 'a.rs', side: 'head', selection: null })).toBeNull();
  });
});

describe('the chip\'s words', () => {
  it('say one line or a span, and where', () => {
    expect(describeLines({ startLine: 12, lineCount: 1 })).toBe('line 12');
    expect(describeLines({ startLine: 10, lineCount: 15 })).toBe('lines 10–24');
    expect(selectionLabel({ path: 'src/lib/a.rs', side: 'head', startLine: 11, lineCount: 2 })).toBe('lines 11–12 · a.rs (head)');
    expect(selectionLabel({ path: 'a.rs', side: 'base', startLine: 7, lineCount: 1 })).toBe('line 7 · a.rs (base)');
  });

  it('read a file by its last segment', () => {
    expect(fileName('src/lib/a.rs')).toBe('a.rs');
    expect(fileName('README.md')).toBe('README.md');
  });
});
