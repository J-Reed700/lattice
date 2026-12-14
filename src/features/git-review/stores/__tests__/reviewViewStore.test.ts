import { beforeEach, describe, expect, it } from 'vitest';

import {
  DEFAULT_CHAT_PX,
  DEFAULT_UNIFIED_PX,
  MAX_CHAT_PX,
  MAX_COLUMN_PX,
  MAX_REVIEWS_WITH_WIDTHS,
  MIN_CHAT_PX,
  MIN_COLUMN_PX,
  REVIEW_VIEW_STORAGE_KEY,
  sanitizePersisted,
  useReviewViewStore,
} from '../reviewViewStore';

const initial = useReviewViewStore.getInitialState();
const state = () => useReviewViewStore.getState();
const stored = () =>
  JSON.parse(localStorage.getItem(REVIEW_VIEW_STORAGE_KEY) ?? 'null') as {
    state: Record<string, unknown>;
    version: number;
  } | null;

beforeEach(() => {
  useReviewViewStore.setState(initial, true);
  localStorage.clear();
});

describe('the toolbar and the layout switches', () => {
  it('cycles the toolbar full, compact, hidden, full', () => {
    expect(state().toolbar).toBe('full');
    state().cycleToolbar();
    expect(state().toolbar).toBe('compact');
    state().cycleToolbar();
    expect(state().toolbar).toBe('hidden');
    state().cycleToolbar();
    expect(state().toolbar).toBe('full');
  });

  it('starts as the design says: unified, tree order, whitespace at its ends, 760 px wide', () => {
    expect(state()).toMatchObject({
      diffMode: 'unified',
      wrap: false,
      columnOrder: 'tree',
      autoCollapseViewed: false,
      diffOptions: { whitespace: 'ignoreTrailing', eol: 'normalize' },
      defaultWidth: { kind: 'px', px: DEFAULT_UNIFIED_PX },
    });
    expect(DEFAULT_UNIFIED_PX).toBe(760);
  });

  it('switches between unified and split, wraps lines, and sets the rest', () => {
    state().toggleDiffMode();
    expect(state().diffMode).toBe('split');
    state().toggleDiffMode();
    expect(state().diffMode).toBe('unified');
    state().setDiffMode('split');
    state().toggleWrap();
    state().setColumnOrder('largest');
    state().setAutoCollapseViewed(true);
    state().setDiffOptions({ whitespace: 'ignoreAll', eol: 'exact' });
    state().toggleFileRail();
    expect(state()).toMatchObject({
      diffMode: 'split',
      wrap: true,
      columnOrder: 'largest',
      autoCollapseViewed: true,
      diffOptions: { whitespace: 'ignoreAll', eol: 'exact' },
      fileRailOpen: false,
    });
  });

  it('toggles per-review override alongside global diffMode and never persists redline globally', () => {
    state().setReviewMode('r1', 'redline');
    expect(state().diffMode).toBe('unified');
    expect(stored()?.state?.diffMode).toBe('unified');
    expect(stored()?.state).not.toHaveProperty('reviewModes');

    // Toggling from a redline override flips out of redline into split, then unified.
    state().toggleDiffMode('r1', 'redline');
    expect(state().diffMode).toBe('split');
    expect(state().reviewModes.r1).toBe('split');

    state().toggleDiffMode('r1', 'split');
    expect(state().diffMode).toBe('unified');
    expect(state().reviewModes.r1).toBe('unified');

    // Legacy persisted redline values sanitize back to unified.
    expect(sanitizePersisted({ diffMode: 'redline' }).diffMode).toBe('unified');
  });

  it('keeps a fixed default width within the allowed range, and a fit as it is', () => {
    state().setDefaultWidth({ kind: 'px', px: 10 });
    expect(state().defaultWidth).toEqual({ kind: 'px', px: MIN_COLUMN_PX });
    state().setDefaultWidth({ kind: 'px', px: 99_999 });
    expect(state().defaultWidth).toEqual({ kind: 'px', px: MAX_COLUMN_PX });
    state().setDefaultWidth({ kind: 'fit', across: 2 });
    expect(state().defaultWidth).toEqual({ kind: 'fit', across: 2 });
  });
});

describe('the chat beside the columns', () => {
  it('starts open, on the right, as wide as Explorer\'s chat', () => {
    expect(state()).toMatchObject({ chatOpen: true, chatSide: 'right', chatWidth: DEFAULT_CHAT_PX });
    expect(DEFAULT_CHAT_PX).toBe(440);
  });

  it('collapses to nothing and opens again', () => {
    state().toggleChat();
    expect(state().chatOpen).toBe(false);
    state().toggleChat();
    expect(state().chatOpen).toBe(true);
    state().setChatOpen(false);
    expect(state().chatOpen).toBe(false);
  });

  it('swaps sides', () => {
    state().swapChatSide();
    expect(state().chatSide).toBe('left');
    state().swapChatSide();
    expect(state().chatSide).toBe('right');
  });

  it('is kept between 340 and 900 px and rounded', () => {
    state().setChatWidth(10);
    expect(state().chatWidth).toBe(MIN_CHAT_PX);
    state().setChatWidth(5_000);
    expect(state().chatWidth).toBe(MAX_CHAT_PX);
    state().setChatWidth(512.4);
    expect(state().chatWidth).toBe(512);
  });

  it('ignores a width that is not a number', () => {
    state().setChatWidth(600);
    state().setChatWidth(Number.NaN);
    expect(state().chatWidth).toBe(600);
  });

  it('is saved with the preferences', () => {
    state().swapChatSide();
    state().setChatWidth(600);
    state().setChatOpen(false);
    expect(stored()?.state).toMatchObject({ chatOpen: false, chatSide: 'left', chatWidth: 600 });
  });

  it('is read back from storage, and defaults for what is not valid', async () => {
    localStorage.setItem(
      REVIEW_VIEW_STORAGE_KEY,
      JSON.stringify({ version: 1, state: { chatOpen: false, chatSide: 'left', chatWidth: 99_999 } }),
    );
    await useReviewViewStore.persist.rehydrate();
    expect(state()).toMatchObject({ chatOpen: false, chatSide: 'left', chatWidth: MAX_CHAT_PX });

    localStorage.setItem(
      REVIEW_VIEW_STORAGE_KEY,
      JSON.stringify({ version: 1, state: { chatOpen: 'no', chatSide: 'above', chatWidth: 'wide' } }),
    );
    await useReviewViewStore.persist.rehydrate();
    expect(state()).toMatchObject({ chatOpen: true, chatSide: 'right', chatWidth: DEFAULT_CHAT_PX });
  });
});

describe("a column's own width", () => {
  it('is clamped to 420 to 2,400 px and rounded', () => {
    state().setColumnWidth('r1', 'a.rs', 100);
    state().setColumnWidth('r1', 'b.rs', 5_000);
    state().setColumnWidth('r1', 'c.rs', 800.6);
    expect(state().columnWidths.r1).toEqual({ 'a.rs': 420, 'b.rs': 2_400, 'c.rs': 801 });
  });

  it('ignores a width that is not a number', () => {
    state().setColumnWidth('r1', 'a.rs', Number.NaN);
    expect(state().columnWidths).toEqual({});
    expect(state().columnWidthReviews).toEqual([]);
  });

  it('is cleared with null, and a review with none left is forgotten', () => {
    state().setColumnWidth('r1', 'a.rs', 600);
    state().setColumnWidth('r1', 'b.rs', 700);
    state().setColumnWidth('r1', 'a.rs', null);
    expect(state().columnWidths.r1).toEqual({ 'b.rs': 700 });
    state().setColumnWidth('r1', 'b.rs', null);
    expect(state().columnWidths).toEqual({});
    expect(state().columnWidthReviews).toEqual([]);
  });

  it('clearing a width that was never set changes nothing', () => {
    state().setColumnWidth('r1', 'a.rs', 600);
    const before = state().columnWidths;
    state().setColumnWidth('r1', 'other.rs', null);
    expect(state().columnWidths).toBe(before);
  });

  it('is kept for the last 50 reviews touched, the oldest dropped first', () => {
    for (let at = 0; at < MAX_REVIEWS_WITH_WIDTHS; at += 1) state().setColumnWidth(`r${at}`, 'a.rs', 600);
    expect(Object.keys(state().columnWidths)).toHaveLength(MAX_REVIEWS_WITH_WIDTHS);

    // Touching the oldest makes it the newest, so the next one evicts r1.
    state().setColumnWidth('r0', 'b.rs', 700);
    state().setColumnWidth('r50', 'a.rs', 600);
    expect(state().columnWidths.r1).toBeUndefined();
    expect(state().columnWidths.r0).toEqual({ 'a.rs': 600, 'b.rs': 700 });
    expect(state().columnWidthReviews).toHaveLength(MAX_REVIEWS_WITH_WIDTHS);
    expect(state().columnWidthReviews[state().columnWidthReviews.length - 1]).toBe('r50');
    expect(Object.keys(state().columnWidths).sort()).toEqual([...state().columnWidthReviews].sort());
  });
});

describe('what belongs to the session', () => {
  it('collapses a column and expands it again', () => {
    state().toggleCollapsed('a.rs');
    expect(state().collapsed).toEqual({ 'a.rs': true });
    state().toggleCollapsed('a.rs');
    expect(state().collapsed).toEqual({});
  });

  it('remembers the viewed columns the reader opened, and forgets one when it is folded again', () => {
    state().setReopened('a.rs', true);
    state().setReopened('b.rs', true);
    expect(state().reopened).toEqual({ 'a.rs': true, 'b.rs': true });
    state().setReopened('a.rs', false);
    expect(state().reopened).toEqual({ 'b.rs': true });
  });

  it('is forgotten with the review: collapsed and reopened columns, focus and selection', () => {
    state().toggleCollapsed('a.rs');
    state().setReopened('a.rs', true);
    state().setFocusedPath('a.rs');
    state().setSelection({ path: 'a.rs', side: 'head', startLine: 3, lineCount: 2 });
    state().resetSession();
    expect(state()).toMatchObject({ collapsed: {}, reopened: {}, focusedPath: null, selection: null });
  });

  it('publishes the columns on screen, and keeps the same list when they have not changed', () => {
    state().setVisiblePaths(['a.rs', 'b.rs']);
    const published = state().visiblePaths;
    expect(published).toEqual(['a.rs', 'b.rs']);
    state().setVisiblePaths(['a.rs', 'b.rs']);
    expect(state().visiblePaths).toBe(published);
    state().setVisiblePaths(['b.rs']);
    expect(state().visiblePaths).toEqual(['b.rs']);
  });

  it('forgets the columns on screen with the review', () => {
    state().setVisiblePaths(['a.rs']);
    state().resetSession();
    expect(state().visiblePaths).toEqual([]);
  });

  it('is not saved, and the preferences are, under one key', () => {
    state().toggleCollapsed('a.rs');
    state().setFocusedPath('a.rs');
    state().setSelection({ path: 'a.rs', side: 'base', startLine: 1, lineCount: 1 });
    state().toggleWrap();
    const saved = stored();
    expect(saved?.version).toBe(1);
    expect(saved?.state).toMatchObject({ wrap: true, toolbar: 'full', diffMode: 'unified' });
    expect(REVIEW_VIEW_STORAGE_KEY).toMatch(/^review\./);
    expect(saved?.state).not.toHaveProperty('collapsed');
    expect(saved?.state).not.toHaveProperty('focusedPath');
    expect(saved?.state).not.toHaveProperty('selection');
    expect(saved?.state).not.toHaveProperty('visiblePaths');
  });
});

describe('reading storage back', () => {
  const load = async (value: unknown) => {
    localStorage.setItem(REVIEW_VIEW_STORAGE_KEY, JSON.stringify(value));
    await useReviewViewStore.persist.rehydrate();
  };

  it('restores what was saved', async () => {
    await load({
      version: 1,
      state: { toolbar: 'hidden', diffMode: 'split', wrap: true, columnOrder: 'unviewed', defaultWidth: { kind: 'fit', across: 3 } },
    });
    expect(state()).toMatchObject({ toolbar: 'hidden', diffMode: 'split', wrap: true, columnOrder: 'unviewed', defaultWidth: { kind: 'fit', across: 3 } });
  });

  it('migrates another version by keeping what still reads as valid and defaulting the rest', async () => {
    await load({
      version: 0,
      state: {
        toolbar: 'sideways',
        diffMode: 'split',
        wrap: 'yes',
        defaultWidth: { kind: 'px', px: 99_999 },
        diffOptions: { whitespace: 'ignoreAll', eol: 'nonsense' },
        columnWidths: { r1: { 'a.rs': 50, 'b.rs': 'wide' } },
        columnWidthReviews: ['r1', 'gone', 7],
      },
    });
    expect(state()).toMatchObject({
      toolbar: 'full',
      diffMode: 'split',
      wrap: false,
      defaultWidth: { kind: 'px', px: MAX_COLUMN_PX },
      diffOptions: { whitespace: 'ignoreAll', eol: 'normalize' },
      columnWidths: { r1: { 'a.rs': MIN_COLUMN_PX } },
      columnWidthReviews: ['r1'],
    });
  });

  it('checks a stored value of the current version too', async () => {
    await load({ version: 1, state: { toolbar: 'hidden', columnOrder: 'by-mood', fileRailOpen: 'maybe' } });
    expect(state()).toMatchObject({ toolbar: 'hidden', columnOrder: 'tree', fileRailOpen: true });
  });

  it('takes its defaults from storage that holds nothing usable', () => {
    expect(sanitizePersisted(null)).toMatchObject({ toolbar: 'full', diffMode: 'unified', columnWidths: {}, columnWidthReviews: [] });
    expect(sanitizePersisted('text')).toMatchObject({ toolbar: 'full' });
    expect(sanitizePersisted([1, 2])).toMatchObject({ toolbar: 'full' });
  });

  it('bounds stored widths to the last 50 reviews', () => {
    const reviews = Array.from({ length: 60 }, (_, at) => `r${at}`);
    const widths = Object.fromEntries(reviews.map((id) => [id, { 'a.rs': 600 }]));
    const kept = sanitizePersisted({ columnWidths: widths, columnWidthReviews: reviews });
    expect(kept.columnWidthReviews).toEqual(reviews.slice(-MAX_REVIEWS_WITH_WIDTHS));
    expect(Object.keys(kept.columnWidths)).toHaveLength(MAX_REVIEWS_WITH_WIDTHS);
  });
});

describe('how close the reader is', () => {
  it('starts at the strip, and steps nearer and further without leaving the ends', () => {
    expect(state().zoom).toBe('strip');
    state().zoomBy(1);
    expect(state().zoom).toBe('focus');
    state().zoomBy(1);
    expect(state().zoom).toBe('focus');
    state().zoomBy(-1);
    state().zoomBy(-1);
    expect(state().zoom).toBe('map');
    state().zoomBy(-1);
    expect(state().zoom).toBe('map');
  });

  it('is set to a level, belongs to the session, and is not saved', () => {
    state().setZoom('map');
    expect(state().zoom).toBe('map');
    expect(stored()?.state ?? {}).not.toHaveProperty('zoom');
    state().resetSession();
    expect(state().zoom).toBe('strip');
  });
});

describe('the size of the code', () => {
  it('starts at 12.5 px and moves in half pixels between 10 and 20', () => {
    expect(state().codePx).toBe(12.5);
    state().stepCode(1);
    expect(state().codePx).toBe(13);
    state().stepCode(-1);
    state().stepCode(-1);
    expect(state().codePx).toBe(12);
    state().setCodePx(99);
    expect(state().codePx).toBe(20);
    state().setCodePx(1);
    expect(state().codePx).toBe(10);
  });

  it('goes back to the usual size with a step of none, and ignores a size that is not a number', () => {
    state().setCodePx(17);
    state().stepCode(0);
    expect(state().codePx).toBe(12.5);
    state().setCodePx(Number.NaN);
    expect(state().codePx).toBe(12.5);
  });

  it('is saved with the preferences, and read back checked', async () => {
    state().setCodePx(14);
    expect(stored()?.state).toMatchObject({ codePx: 14 });
    localStorage.setItem(REVIEW_VIEW_STORAGE_KEY, JSON.stringify({ version: 1, state: { codePx: 'big' } }));
    await useReviewViewStore.persist.rehydrate();
    expect(state().codePx).toBe(12.5);
    expect(sanitizePersisted({ codePx: 400 }).codePx).toBe(20);
  });
});
