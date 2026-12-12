import { createRef, useImperativeHandle, type Ref } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { isMacOS } from '@/config/shortcuts';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';

import { anchorFixture, commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { fileFixture, reviewFixture } from '../../__tests__/fixtures';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useReviewViewStore, type LineSelection } from '../../stores/reviewViewStore';
import { ColumnStrip, type ColumnStripHandle, type ColumnStripProps } from '../ColumnStrip';

import type { DiffViewHandle } from '../DiffView';

const mocks = vi.hoisted(() => {
  const handles = new Map<string, { goToChange: Mock; scrollPage: Mock; openSearch: Mock; currentChange: Mock }>();
  const side = { text: 'x\n', binary: false, tooLarge: false, lossy: false, lfs: false, lineEnding: 'lf', lineCount: 1, size: 2 };
  return {
    handles,
    setViewed: vi.fn(),
    accept: vi.fn(),
    dismiss: vi.fn(),
    /** What the discussions' read answers with. */
    discussions: [] as unknown[],
    /** What a comparison with an earlier round answers with: still loading, unless a test says. */
    interdiff: undefined as unknown,
    prefetch: vi.fn(() => Promise.resolve()),
    diff: { path: 'x', base: side, head: side, diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } },
    /** What each column asked `useFileDiff` for, render by render. */
    reads: [] as Array<{ path: string; enabled?: boolean; extended?: boolean }>,
    /** The columns the strip mounts: all of them, until a test steps the window along. */
    window: { from: 0, to: Number.POSITIVE_INFINITY },
    handleFor(path: string) {
      let handle = handles.get(path);
      if (!handle) {
        handle = { goToChange: vi.fn(() => true), scrollPage: vi.fn(), openSearch: vi.fn(), currentChange: vi.fn(() => null) };
        handles.set(path, handle);
      }
      return handle;
    },
  };
});

// The diff itself is DiffView's, tested there: the strip only needs a column's handle.
vi.mock('../DiffView', () => ({
  DiffView: ({
    path,
    wholeFile,
    blocks,
    ref,
  }: {
    path: string;
    wholeFile: boolean;
    blocks?: Array<{ key: string }>;
    ref?: Ref<DiffViewHandle>;
  }) => {
    useImperativeHandle(ref, () => mocks.handleFor(path));
    return <div data-testid={`diff:${path}`} data-whole={String(wholeFile)} data-blocks={(blocks ?? []).map((block) => block.key).join(',')} />;
  },
}));

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));

// The discussions are read and written through the backend, which the hooks' own tests cover.
vi.mock('../../api/discussions', () => {
  const idle = () => ({ mutate: vi.fn(), isPending: false, error: null, reset: vi.fn() });
  return {
    useDiscussions: () => ({ data: mocks.discussions, isError: false, error: null }),
    useAcceptDrafts: () => ({ mutate: mocks.accept, isPending: false, error: null, reset: vi.fn() }),
    useDismissDrafts: () => ({ mutate: mocks.dismiss, isPending: false, error: null, reset: vi.fn() }),
    useInterdiff: () => ({ data: mocks.interdiff, isPending: mocks.interdiff === undefined, isError: false, error: null, refetch: vi.fn() }),
    useAddDiscussion: idle,
    useAddComment: idle,
    useEditComment: idle,
    useDeleteComment: idle,
    useSetDiscussionState: idle,
  };
});

vi.mock('../../api/queries', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/queries')>()),
  useFileDiff: (args: { path: string; enabled?: boolean; extended?: boolean }) => {
    mocks.reads.push({ path: args.path, enabled: args.enabled, extended: args.extended });
    return { data: mocks.diff, isPending: false, isError: false, error: null, refetch: vi.fn() };
  },
  usePrefetchFileDiff: () => mocks.prefetch,
  useSetViewed: () => ({ mutate: mocks.setViewed }),
}));

// jsdom has no layout: every column is "near", as it would be on a strip wide enough to show them all.
vi.mock('@tanstack/react-virtual', () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_value, index) => ({ index })).filter(
        ({ index }) => index >= mocks.window.from && index <= mocks.window.to,
      ),
    measure: vi.fn(),
    scrollOffset: 0,
  }),
}));

const initial = useReviewViewStore.getInitialState();
/** The command key as the keymap reads it on this platform. */
const mod = isMacOS() ? { metaKey: true } : { ctrlKey: true };
const initialDiscussions = useDiscussionViewStore.getInitialState();
const focused = () => useReviewViewStore.getState().focusedPath;
const widthOf = (path: string, label = 'modified') =>
  screen.getByRole('group', { name: `${path}, ${label}` }).style.width;

function show(files: Wire.FileChangeDto[], extra: { review?: Wire.GitReviewDto; onAskChat?: ColumnStripProps['onAskChat'] } = {}) {
  const ref = createRef<ColumnStripHandle>();
  const client = new QueryClient();
  const strip = (list: Wire.FileChangeDto[]) => (
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <ColumnStrip ref={ref} review={extra.review ?? reviewFixture()} files={list} onAskChat={extra.onAskChat} />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
  const rendered = render(strip(files));
  const handle = (action: Parameters<ColumnStripHandle['handle']>[0]) => {
    let handled = false as boolean;
    act(() => {
      handled = ref.current!.handle(action);
    });
    return handled;
  };
  return {
    ref,
    handle,
    rerenderWith: (list: Wire.FileChangeDto[]) => rendered.rerender(strip(list)),
    unmount: rendered.unmount,
  };
}

const THREE = () => [fileFixture('src/a.rs'), fileFixture('src/b.rs'), fileFixture('docs/c.md')];
const region = () => screen.getByRole('region', { name: 'Changed files' });

beforeEach(() => {
  useReviewViewStore.setState(initial, true);
  useDiscussionViewStore.setState(initialDiscussions, true);
  useToastStore.setState({ toasts: [] });
  localStorage.clear();
  mocks.handles.clear();
  mocks.discussions = [];
  mocks.interdiff = undefined;
  mocks.accept.mockClear();
  mocks.dismiss.mockClear();
  mocks.setViewed.mockClear();
  mocks.prefetch.mockClear();
  mocks.reads.length = 0;
  mocks.window.from = 0;
  mocks.window.to = Number.POSITIVE_INFINITY;
});

afterEach(() => {
  vi.useRealTimers();
});

describe('ColumnStrip', () => {
  it('is a labelled region with a group for each file, named by its path and status', () => {
    show(THREE());
    expect(region()).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'src/a.rs, modified' })).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'docs/c.md, modified' })).toBeInTheDocument();
    expect(screen.getAllByRole('group')).toHaveLength(3);
  });

  it('starts a divider where the directory changes, in tree order only', () => {
    show(THREE());
    const dividers = () => region().querySelectorAll('.review-divider');
    expect(dividers()).toHaveLength(1);
    expect(dividers()[0]).toHaveTextContent('docs');
    act(() => useReviewViewStore.getState().setColumnOrder('largest'));
    expect(dividers()).toHaveLength(0);
  });

  it('sizes a column from the store: the default, the reader’s own, a split view’s double', () => {
    show(THREE());
    expect(widthOf('src/a.rs')).toBe('760px');
    act(() => useReviewViewStore.getState().setColumnWidth('r1', 'src/a.rs', 900));
    expect(widthOf('src/a.rs')).toBe('900px');
    expect(widthOf('src/b.rs')).toBe('760px');
    act(() => useReviewViewStore.getState().setDiffMode('split'));
    expect(widthOf('src/b.rs')).toBe('1520px');
    expect(widthOf('src/a.rs')).toBe('900px');
  });

  it('puts the first column in focus, and another when the focused file is no longer listed', () => {
    const { rerenderWith } = show(THREE());
    expect(focused()).toBe('src/a.rs');
    rerenderWith([fileFixture('src/b.rs'), fileFixture('docs/c.md')]);
    expect(focused()).toBe('src/b.rs');
  });
});

describe('moving between columns', () => {
  it('steps, jumps to the ends and stops at them, scrolling each column to the strip’s start', () => {
    const { handle } = show(THREE());
    expect(handle('nextColumn')).toBe(true);
    expect(focused()).toBe('src/b.rs');
    expect(region().scrollLeft).toBe(760);

    handle('lastColumn');
    expect(focused()).toBe('docs/c.md');
    expect(region().scrollLeft).toBe(1520);

    handle('nextColumn');
    expect(focused()).toBe('docs/c.md');
    handle('prevColumn');
    expect(focused()).toBe('src/b.rs');
    handle('firstColumn');
    expect(focused()).toBe('src/a.rs');
    expect(region().scrollLeft).toBe(0);
    handle('prevColumn');
    expect(focused()).toBe('src/a.rs');
  });

  it('announces the current column to a screen reader', () => {
    const { handle } = show(THREE());
    handle('nextColumn');
    expect(screen.getByRole('status')).toHaveTextContent('src/b.rs, modified, 2 of 3');
    handle('lastColumn');
    expect(screen.getByRole('status')).toHaveTextContent('docs/c.md, modified, 3 of 3');
  });

  it('scrolls to a file a rail names', () => {
    const { ref } = show(THREE());
    act(() => ref.current!.scrollToPath('docs/c.md'));
    expect(focused()).toBe('docs/c.md');
    expect(region().scrollLeft).toBe(1520);
  });

  it('sends the change and page keys to the current column’s diff', () => {
    const { handle } = show(THREE());
    handle('nextColumn');
    handle('nextChange');
    handle('prevChange');
    handle('pageDown');
    handle('pageUp');
    const current = mocks.handleFor('src/b.rs');
    expect(current.goToChange.mock.calls).toEqual([[1], [-1]]);
    expect(current.scrollPage.mock.calls).toEqual([[1], [-1]]);
    expect(mocks.handleFor('src/a.rs').goToChange).not.toHaveBeenCalled();
  });

  it('handles none of the keys that are not its own', () => {
    const { handle } = show(THREE());
    expect(handle('overview')).toBe(false);
    expect(handle('toggleDiffMode')).toBe(false);
    expect(handle('refresh')).toBe(false);
  });

  it('handles nothing when there are no columns', () => {
    const { handle } = show([]);
    expect(handle('nextColumn')).toBe(false);
    expect(handle('toggleViewed')).toBe(false);
  });

  it('follows the reader’s own scrolling to the column at the left edge, once it has landed', () => {
    vi.useFakeTimers();
    show(THREE());
    region().scrollLeft = 800;
    fireEvent.scroll(region());
    act(() => {
      vi.advanceTimersByTime(60);
    });
    expect(focused()).toBe('src/a.rs');
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(focused()).toBe('src/b.rs');
    expect(screen.getByRole('status')).toHaveTextContent('src/b.rs, modified, 2 of 3');
  });

  it('keeps the column a key asked for, though the strip cannot scroll it to the edge, until the reader scrolls', () => {
    vi.useFakeTimers();
    const { handle } = show(THREE());
    handle('lastColumn');
    // The strip ends before the last column reaches its left edge.
    region().scrollLeft = 1000;
    fireEvent.scroll(region());
    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(focused()).toBe('docs/c.md');

    fireEvent.wheel(region());
    region().scrollLeft = 0;
    fireEvent.scroll(region());
    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(focused()).toBe('src/a.rs');
  });

  it('focuses the column the reader works in', () => {
    show(THREE());
    fireEvent.pointerDown(screen.getByTestId('diff:docs/c.md'));
    expect(focused()).toBe('docs/c.md');
  });
});

describe('viewed', () => {
  it('marks the file viewed and moves on to the next one not viewed', () => {
    const files = [fileFixture('a.rs'), fileFixture('b.rs', { viewed: 'yes' }), fileFixture('c.rs'), fileFixture('d.rs')];
    const { handle } = show(files);
    handle('toggleViewed');
    expect(mocks.setViewed).toHaveBeenCalledWith({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    expect(focused()).toBe('c.rs');
    expect(region().scrollLeft).toBe(1520);
  });

  it('clears the mark and stays on the file', () => {
    const { handle } = show([fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs')]);
    handle('toggleViewed');
    expect(mocks.setViewed).toHaveBeenCalledWith({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: false });
    expect(focused()).toBe('a.rs');
  });

  it('takes a file changed since it was viewed as not viewed, and marks it again', () => {
    const { handle } = show([fileFixture('a.rs', { viewed: 'changedSince' }), fileFixture('b.rs', { viewed: 'yes' })]);
    handle('toggleViewed');
    expect(mocks.setViewed).toHaveBeenCalledWith({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    // Nothing after it is left to view.
    expect(focused()).toBe('a.rs');
  });

  it('stays where it is when nothing after the file is left to view', () => {
    const { handle } = show([fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs')]);
    handle('nextColumn');
    handle('toggleViewed');
    expect(focused()).toBe('b.rs');
  });

  it('is what the column’s checkbox does too', () => {
    show([fileFixture('a.rs'), fileFixture('b.rs')]);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Viewed: a.rs' }));
    expect(mocks.setViewed).toHaveBeenCalledWith({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    expect(focused()).toBe('b.rs');
  });
});

describe('collapsing', () => {
  it('folds the current column to a 36 px tab and unfolds it again', () => {
    const { handle } = show(THREE());
    handle('toggleCollapse');
    expect(useReviewViewStore.getState().collapsed).toEqual({ 'src/a.rs': true });
    expect(widthOf('src/a.rs')).toBe('36px');
    const tab = screen.getByRole('button', { name: 'Expand src/a.rs' });
    expect(tab).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(tab);
    expect(useReviewViewStore.getState().collapsed).toEqual({});
    expect(widthOf('src/a.rs')).toBe('760px');
  });

  it('folds a viewed file by itself when the setting says so, and the reader can open it', () => {
    act(() => useReviewViewStore.getState().setAutoCollapseViewed(true));
    const { handle } = show([fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs')]);
    expect(widthOf('a.rs')).toBe('36px');
    expect(widthOf('b.rs')).toBe('760px');

    fireEvent.click(screen.getByRole('button', { name: 'Expand a.rs' }));
    expect(widthOf('a.rs')).toBe('760px');
    expect(useReviewViewStore.getState().collapsed).toEqual({});

    // Folding it by hand again is the reader's own fold.
    handle('toggleCollapse');
    expect(widthOf('a.rs')).toBe('36px');
  });

  it('does not fold a viewed file when the setting is off', () => {
    show([fileFixture('a.rs', { viewed: 'yes' })]);
    expect(widthOf('a.rs')).toBe('760px');
  });

  it('keeps a hand-folded column folded across a change of files', () => {
    const { handle, rerenderWith } = show(THREE());
    handle('toggleCollapse');
    rerenderWith([...THREE().slice(0, 2), fileFixture('docs/d.md')]);
    expect(widthOf('src/a.rs')).toBe('36px');
  });
});

describe('widths', () => {
  it('widens and narrows the current column by 80 px', () => {
    const { handle } = show(THREE());
    handle('wider');
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 840 });
    handle('narrower');
    handle('narrower');
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 680 });
    expect(widthOf('src/a.rs')).toBe('680px');
  });

  it('stops at the smallest width', () => {
    const { handle } = show(THREE());
    for (let press = 0; press < 8; press += 1) handle('narrower');
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 420 });
  });

  it('leaves a folded column alone', () => {
    const { handle } = show(THREE());
    handle('toggleCollapse');
    handle('wider');
    expect(useReviewViewStore.getState().columnWidths).toEqual({});
  });

  it('follows a dragged edge, and keeps the width when it is let go', () => {
    show(THREE());
    const edge = screen.getByRole('separator', { name: 'Width of src/a.rs' });
    fireEvent.pointerDown(edge, { button: 0, clientX: 100, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 220, pointerId: 1 });
    expect(widthOf('src/a.rs')).toBe('880px');
    expect(useReviewViewStore.getState().columnWidths).toEqual({});
    fireEvent.pointerUp(edge, { clientX: 220, pointerId: 1 });
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 880 });
  });

  it('clamps a dragged width, and takes the arrow keys on the edge', () => {
    show(THREE());
    const edge = screen.getByRole('separator', { name: 'Width of src/a.rs' });
    fireEvent.pointerDown(edge, { button: 0, clientX: 500, pointerId: 1 });
    fireEvent.pointerMove(edge, { clientX: 0, pointerId: 1 });
    expect(widthOf('src/a.rs')).toBe('420px');
    fireEvent.pointerUp(edge, { clientX: 5000, pointerId: 1 });
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 2400 });
    fireEvent.keyDown(edge, { key: 'ArrowLeft' });
    expect(useReviewViewStore.getState().columnWidths.r1).toEqual({ 'src/a.rs': 2320 });
  });
});

describe('order', () => {
  it('shows the columns in the order the store says', () => {
    const files = [
      fileFixture('a.rs', { added: 1, removed: 0 }),
      fileFixture('b.rs', { added: 50, removed: 0 }),
    ];
    show(files);
    const names = () => screen.getAllByRole('group').map((group) => group.getAttribute('data-path'));
    expect(names()).toEqual(['a.rs', 'b.rs']);
    act(() => useReviewViewStore.getState().setColumnOrder('largest'));
    expect(names()).toEqual(['b.rs', 'a.rs']);
  });
});

describe('prefetch', () => {
  it('asks for the next two columns’ diffs as a column becomes the current one', () => {
    const files = ['a.rs', 'b.rs', 'c.rs', 'd.rs'].map((path) => fileFixture(path));
    show(files);
    const options = useReviewViewStore.getState().diffOptions;
    expect((mocks.prefetch.mock.calls as unknown[][]).map((call) => call[0])).toEqual([
      { reviewId: 'r1', snapshotId: 's1', path: 'b.rs', options },
      { reviewId: 'r1', snapshotId: 's1', path: 'c.rs', options },
    ]);
  });

  it('goes on from the current column, and leaves the columns a long jump passes to be fetched where it lands', () => {
    const files = Array.from({ length: 20 }, (_value, index) => fileFixture(`f${String(index).padStart(2, '0')}.rs`));
    const { handle } = show(files);
    const asked = () => (mocks.prefetch.mock.calls as unknown[][]).map((call) => (call[0] as { path: string }).path);
    expect(asked()).toEqual(['f01.rs', 'f02.rs']);
    handle('nextColumn');
    expect(asked().slice(2)).toEqual(['f02.rs', 'f03.rs']);
    mocks.prefetch.mockClear();
    handle('lastColumn');
    expect(asked()).toEqual([]);
  });

  it('skips a column that is folded, and a submodule, which has no diff to fetch', () => {
    const files = [fileFixture('a.rs'), fileFixture('sub', { status: 'submodule' }), fileFixture('c.rs')];
    act(() => useReviewViewStore.getState().toggleCollapsed('c.rs'));
    show(files);
    expect(mocks.prefetch).not.toHaveBeenCalled();
  });
});

describe('a strip that is moving', () => {
  const twenty = () => Array.from({ length: 20 }, (_value, index) => fileFixture(`f${String(index).padStart(2, '0')}.rs`));
  const fetched = () => [...new Set(mocks.reads.filter((read) => read.enabled).map((read) => read.path))].sort();

  it('fetches only the columns it comes to rest on, not each column a long jump passes', () => {
    vi.useFakeTimers();
    const files = twenty();
    mocks.window.to = 3;
    const { rerenderWith } = show(files);
    expect(fetched()).toEqual(['f00.rs', 'f01.rs', 'f02.rs', 'f03.rs']);

    mocks.reads.length = 0;
    mocks.window.from = 8;
    mocks.window.to = 11;
    fireEvent.scroll(region());
    mocks.window.from = 14;
    mocks.window.to = 17;
    rerenderWith(files);
    mocks.window.from = 16;
    mocks.window.to = 19;
    rerenderWith(files);
    expect(fetched()).toEqual([]);

    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(fetched()).toEqual(['f16.rs', 'f17.rs', 'f18.rs', 'f19.rs']);
  });
});

describe('the current column when the layout changes', () => {
  it('stays at the strip’s start when a mode or an earlier column’s width moves it', () => {
    const { handle } = show(THREE());
    handle('nextColumn');
    expect(region().scrollLeft).toBe(760);
    act(() => useReviewViewStore.getState().setDiffMode('split'));
    expect(region().scrollLeft).toBe(1520);
    act(() => useReviewViewStore.getState().setColumnWidth('r1', 'src/a.rs', 900));
    expect(region().scrollLeft).toBe(900);
    expect(focused()).toBe('src/b.rs');
  });

  it('stays at the strip’s start when the order or the list of files changes', () => {
    const files = [
      fileFixture('a.rs', { added: 1, removed: 0 }),
      fileFixture('b.rs', { added: 50, removed: 0 }),
      fileFixture('c.rs', { added: 10, removed: 0 }),
    ];
    const { handle, rerenderWith } = show(files);
    handle('nextColumn');
    act(() => useReviewViewStore.getState().setColumnOrder('largest'));
    expect(focused()).toBe('b.rs');
    expect(region().scrollLeft).toBe(0);

    act(() => useReviewViewStore.getState().setColumnOrder('tree'));
    handle('lastColumn');
    expect(region().scrollLeft).toBe(1520);
    rerenderWith(files.slice(1));
    expect(focused()).toBe('c.rs');
    expect(region().scrollLeft).toBe(760);
  });

  it('goes to the first column, and scrolls to it, when the current one is no longer listed', () => {
    const { handle, rerenderWith } = show(THREE());
    handle('lastColumn');
    rerenderWith(THREE().slice(0, 2));
    expect(focused()).toBe('src/a.rs');
    expect(region().scrollLeft).toBe(0);
  });

  it('does not take the browser keeping the strip inside its new length for the reader scrolling', () => {
    vi.useFakeTimers();
    const { handle } = show(THREE());
    handle('lastColumn');
    region().scrollLeft = 1520;
    fireEvent.scroll(region());
    act(() => {
      vi.advanceTimersByTime(300);
    });

    // The last column folds, the strip is shorter, and the browser pulls the scroll back.
    handle('toggleCollapse');
    region().scrollLeft = 700;
    fireEvent.scroll(region());
    act(() => {
      vi.advanceTimersByTime(300);
    });
    expect(focused()).toBe('docs/c.md');
  });

  it('goes to the next file where the layout it was folded to puts it, not where it was', () => {
    act(() => useReviewViewStore.getState().setAutoCollapseViewed(true));
    const files = (viewed: 'no' | 'yes') => [fileFixture('a.rs', { viewed }), fileFixture('b.rs'), fileFixture('c.rs')];
    const { handle, rerenderWith } = show(files('no'));
    handle('toggleViewed');
    expect(focused()).toBe('b.rs');
    expect(region().scrollLeft).toBe(760);

    // The mark lands: `a.rs` folds to 36 px, and `b.rs` is now 36 px along.
    rerenderWith(files('yes'));
    expect(region().scrollLeft).toBe(36);
  });
});

describe('what the reader chose in a column', () => {
  it('is kept when the column scrolls out of the strip and back', async () => {
    const user = userEvent.setup();
    const files = THREE();
    mocks.window.to = 2;
    const { rerenderWith } = show(files);
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Show whole file' }));
    expect(screen.getByTestId('diff:src/a.rs')).toHaveAttribute('data-whole', 'true');

    mocks.window.from = 1;
    rerenderWith(files);
    expect(screen.queryByTestId('diff:src/a.rs')).toBeNull();
    mocks.window.from = 0;
    rerenderWith(files);
    expect(screen.getByTestId('diff:src/a.rs')).toHaveAttribute('data-whole', 'true');
  });
});

describe('find', () => {
  it('opens in the current column from anywhere on the page', () => {
    const { handle } = show(THREE());
    handle('nextColumn');
    fireEvent.keyDown(document.body, { key: 'f', ...mod });
    expect(mocks.handleFor('src/b.rs').openSearch).toHaveBeenCalledTimes(1);
  });

  it('opens from a Viewed checkbox, which takes no typing', () => {
    show(THREE());
    fireEvent.keyDown(screen.getByRole('checkbox', { name: 'Viewed: src/a.rs' }), { key: 'f', ...mod });
    expect(mocks.handleFor('src/a.rs').openSearch).toHaveBeenCalledTimes(1);
  });

  it('leaves the command key with another modifier to the system', () => {
    show(THREE());
    fireEvent.keyDown(document.body, { key: 'f', metaKey: true, ctrlKey: true });
    expect(mocks.handleFor('src/a.rs').openSearch).not.toHaveBeenCalled();
  });

  it('leaves the keys of a field being typed in alone', () => {
    show(THREE());
    const input = document.createElement('input');
    document.body.append(input);
    fireEvent.keyDown(input, { key: 'f', ...mod });
    input.remove();
    expect(mocks.handleFor('src/a.rs').openSearch).not.toHaveBeenCalled();
  });
});

describe('discussions', () => {
  const blocksOf = (path: string) => screen.getByTestId(`diff:${path}`).getAttribute('data-blocks');
  const onFile = (id: string, path: string, over: Partial<Wire.DiscussionDto> = {}) =>
    discussionFixture({ id, anchor: anchorFixture({ path, startLine: 3, lineCount: 1 }), ...over });
  const store = () => useDiscussionViewStore.getState();

  it('are read for the review and handed to the column of the file they are on', () => {
    mocks.discussions = [onFile('a1', 'src/a.rs'), onFile('c1', 'docs/c.md'), onFile('a2', 'src/a.rs')];
    show(THREE());
    expect(blocksOf('src/a.rs')).toBe('a1,a2');
    expect(blocksOf('src/b.rs')).toBe('');
    expect(blocksOf('docs/c.md')).toBe('c1');
  });

  it('hand a renamed file’s column the discussions on the lines of the name it had, and walk to them there', () => {
    const renamed = fileFixture('src/new.rs', { oldPath: 'src/old.rs', status: 'renamed' });
    mocks.discussions = [
      onFile('before', 'src/old.rs', { anchor: anchorFixture({ path: 'src/old.rs', side: 'base', startLine: 2, lineCount: 1 }) }),
      onFile('after', 'src/new.rs'),
    ];
    const { handle } = show([fileFixture('src/a.rs'), renamed]);
    expect(blocksOf('src/new.rs')).toBe('before,after');
    expect(blocksOf('src/a.rs')).toBe('');
    handle('nextDiscussion');
    expect(store().focusedDiscussion).toBe('before');
    expect(focused()).toBe('src/new.rs');
  });

  it('start from nothing for each review: what was folded or being written is forgotten', () => {
    store().setFold('old', true);
    store().openComposer({ path: 'src/a.rs', side: 'head', startLine: 1, lineCount: 1 });
    show(THREE());
    expect(store()).toMatchObject({ folds: {}, composer: null });
  });

  describe('n and p', () => {
    beforeEach(() => {
      mocks.discussions = [onFile('a1', 'src/a.rs'), onFile('c1', 'docs/c.md')];
    });

    it('walk the discussions across columns, scrolling to each one, and round the ends', () => {
      const { handle } = show(THREE());
      expect(handle('nextDiscussion')).toBe(true);
      expect(store()).toMatchObject({ focusedDiscussion: 'a1', reveal: 'a1' });
      expect(focused()).toBe('src/a.rs');
      handle('nextDiscussion');
      expect(store()).toMatchObject({ focusedDiscussion: 'c1', reveal: 'c1' });
      expect(focused()).toBe('docs/c.md');
      expect(region().scrollLeft).toBe(1520);
      handle('nextDiscussion');
      expect(store().focusedDiscussion).toBe('a1');
      handle('prevDiscussion');
      expect(store().focusedDiscussion).toBe('c1');
    });

    it('start from the current column when none is focused', () => {
      const { handle } = show(THREE());
      handle('lastColumn');
      handle('prevDiscussion');
      expect(store().focusedDiscussion).toBe('c1');
    });

    it('unfold what holds the discussion: its column, and the discussion itself if it was resolved', () => {
      mocks.discussions = [onFile('c1', 'docs/c.md', { state: 'resolved' })];
      const { handle } = show(THREE());
      handle('lastColumn');
      handle('toggleCollapse');
      expect(widthOf('docs/c.md')).toBe('36px');
      handle('firstColumn');
      handle('nextDiscussion');
      expect(widthOf('docs/c.md')).toBe('760px');
      expect(store().folds).toEqual({ c1: true });
    });

    it('open the band an outdated discussion is in', () => {
      mocks.discussions = [onFile('old', 'src/b.rs', { anchorStatus: 'outdated' })];
      const { handle } = show(THREE());
      handle('nextDiscussion');
      expect(store().bands).toEqual({ 'src/b.rs': true });
      expect(store().focusedDiscussion).toBe('old');
    });

    it('skip what Hide resolved hides', () => {
      mocks.discussions = [onFile('a1', 'src/a.rs', { state: 'resolved' }), onFile('c1', 'docs/c.md')];
      act(() => useDiscussionViewStore.setState({ hideResolved: true }));
      const { handle } = show(THREE());
      handle('nextDiscussion');
      expect(store().focusedDiscussion).toBe('c1');
    });

    it('are not taken when there is no discussion to go to', () => {
      mocks.discussions = [];
      const { handle } = show(THREE());
      expect(handle('nextDiscussion')).toBe(false);
      expect(handle('prevDiscussion')).toBe(false);
    });
  });

  describe('c', () => {
    it('starts a discussion on the lines picked, and goes to their column', () => {
      const { handle } = show(THREE());
      const picked: LineSelection = { path: 'src/b.rs', side: 'head', startLine: 3, lineCount: 2 };
      act(() => useReviewViewStore.getState().setSelection(picked));
      expect(handle('comment')).toBe(true);
      expect(store().composer).toEqual(picked);
      expect(store().reveal).toBe('composer');
      expect(useReviewViewStore.getState().selection).toEqual(picked);
      expect(focused()).toBe('src/b.rs');
    });

    it('starts it on the change the reader is at when nothing is picked, and picks its lines', () => {
      const { handle } = show(THREE());
      const change: LineSelection = { path: 'src/a.rs', side: 'base', startLine: 9, lineCount: 1 };
      mocks.handleFor('src/a.rs').currentChange.mockReturnValue(change);
      expect(handle('comment')).toBe(true);
      expect(store().composer).toEqual(change);
      expect(useReviewViewStore.getState().selection).toEqual(change);
    });

    it('says what to do when there is no change to comment on, and takes the key all the same', () => {
      const { handle } = show(THREE());
      expect(handle('comment')).toBe(true);
      expect(store().composer).toBeNull();
      expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['Pick the lines to comment on']);
    });

    it('does not start one on the old version of a copy, whose lines are its source’s, but does on the copy’s own', () => {
      const { handle } = show([fileFixture('src/a.rs'), fileFixture('src/copy.rs', { status: 'copied', oldPath: 'src/a.rs' })]);
      act(() => useReviewViewStore.getState().setSelection({ path: 'src/copy.rs', side: 'base', startLine: 2, lineCount: 1 }));
      expect(handle('comment')).toBe(true);
      expect(store().composer).toBeNull();
      expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['Those lines are of the file this was copied from']);

      const own: LineSelection = { path: 'src/copy.rs', side: 'head', startLine: 2, lineCount: 1 };
      act(() => useReviewViewStore.getState().setSelection(own));
      handle('comment');
      expect(store().composer).toEqual(own);
    });

    it('does not start one on a file that has no column', () => {
      const { handle } = show(THREE());
      act(() => useReviewViewStore.getState().setSelection({ path: 'filtered/out.rs', side: 'head', startLine: 1, lineCount: 1 }));
      handle('comment');
      expect(store().composer).toBeNull();
    });
  });

  describe('a and d', () => {
    const drafted = () => onFile('d1', 'src/a.rs', { comments: [commentFixture(), draftFixture({ id: 'c-draft' }), draftFixture({ id: 'c-draft-2' })] });

    it('accept or dismiss the drafts in the discussion the reader is at', () => {
      mocks.discussions = [drafted()];
      const { handle } = show(THREE());
      act(() => store().setFocusedDiscussion('d1'));
      expect(handle('acceptDraft')).toBe(true);
      expect(mocks.accept).toHaveBeenCalledWith({ reviewId: 'r1', commentIds: ['c-draft', 'c-draft-2'] });
      expect(handle('dismissDraft')).toBe(true);
      expect(mocks.dismiss).toHaveBeenCalledWith({ reviewId: 'r1', commentIds: ['c-draft', 'c-draft-2'] });
    });

    it('do nothing where there is no draft, or no discussion the reader is at', () => {
      mocks.discussions = [onFile('d1', 'src/a.rs')];
      const { handle } = show(THREE());
      expect(handle('acceptDraft')).toBe(false);
      act(() => store().setFocusedDiscussion('d1'));
      expect(handle('acceptDraft')).toBe(false);
      expect(handle('dismissDraft')).toBe(false);
      expect(mocks.accept).not.toHaveBeenCalled();
      expect(mocks.dismiss).not.toHaveBeenCalled();
    });
  });

  describe('⌘↵', () => {
    it('asks the chat about the lines picked', () => {
      const onAskChat = vi.fn();
      const { handle } = show(THREE(), { onAskChat });
      act(() => useReviewViewStore.getState().setSelection({ path: 'src/b.rs', side: 'base', startLine: 4, lineCount: 3 }));
      expect(handle('askChat')).toBe(true);
      expect(onAskChat).toHaveBeenCalledWith({ path: 'src/b.rs', side: 'base', selection: { start: 4, count: 3 } });
    });

    it('asks about the file the reader is in when no lines are picked', () => {
      const onAskChat = vi.fn();
      const { handle } = show(THREE(), { onAskChat });
      handle('nextColumn');
      handle('askChat');
      expect(onAskChat).toHaveBeenCalledWith({ path: 'src/b.rs', side: 'head', selection: null });
    });

    it('is not taken without a chat to ask', () => {
      const { handle } = show(THREE());
      expect(handle('askChat')).toBe(false);
    });
  });
});

describe('the columns on screen', () => {
  it('are published for the chat’s sake: those in view, in the strip’s order', () => {
    show(THREE());
    expect(useReviewViewStore.getState().visiblePaths).toEqual(['src/a.rs', 'src/b.rs', 'docs/c.md']);
  });

  it('follow the strip as it moves', () => {
    mocks.window.from = 1;
    mocks.window.to = 1;
    show(THREE());
    expect(useReviewViewStore.getState().visiblePaths).toEqual(['src/b.rs']);
  });
});

describe('comparing with an earlier round', () => {
  const commitReview = (latestSequence: number) =>
    reviewFixture({ latestSequence, snapshot: { ...reviewFixture().snapshot, headKind: 'commit', sequence: latestSequence } });
  const openMenu = async () => {
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await screen.findByRole('menuitem', { name: 'Copy path' });
  };

  it('is offered to a column of a review with a commit head and more than one round', async () => {
    show(THREE(), { review: commitReview(3) });
    await openMenu();
    expect(screen.getByRole('menuitem', { name: 'Compare with round 1' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Compare with round 2' })).toBeInTheDocument();
  });

  it('is offered for a head made of the files on disk too, which the backend kept the versions of', async () => {
    // `reviewFixture` is a review of the files on disk.
    show(THREE(), { review: reviewFixture({ latestSequence: 3 }) });
    await openMenu();
    expect(screen.getByRole('menuitem', { name: 'Compare with round 1' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Compare with round 2' })).toBeInTheDocument();
  });

  it('is not offered with one round', async () => {
    show(THREE(), { review: commitReview(1) });
    await openMenu();
    expect(screen.queryByRole('menuitem', { name: /Compare with round/ })).toBeNull();
  });

  it('starts no discussion on a comparison’s lines, and n and p walk past that column’s discussions', async () => {
    const on = (id: string, path: string) =>
      discussionFixture({ id, anchor: anchorFixture({ path, startLine: 3, lineCount: 1 }) });
    mocks.discussions = [on('a1', 'src/a.rs'), on('c1', 'docs/c.md')];
    // The comparison has loaded, so the column shows it, and the reader can be at one of its changes.
    mocks.interdiff = mocks.diff;
    const { handle } = show(THREE(), { review: commitReview(3) });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Compare with round 1' }));
    act(() => useReviewViewStore.getState().setFocusedPath('src/a.rs'));
    mocks.handleFor('src/a.rs').currentChange.mockReturnValue({ path: 'src/a.rs', side: 'head', startLine: 9, lineCount: 1 });

    expect(handle('comment')).toBe(true);
    expect(useDiscussionViewStore.getState().composer).toBeNull();
    expect(useReviewViewStore.getState().selection).toBeNull();
    expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['Go back to this round to comment']);

    handle('nextDiscussion');
    expect(useDiscussionViewStore.getState().focusedDiscussion).toBe('c1');
  });
});
