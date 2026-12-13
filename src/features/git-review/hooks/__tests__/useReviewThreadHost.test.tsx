import { render, renderHook, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest';

import { isReviewHostingRoot, reviewFocusFor, revealInReview, revealOnDiskInReview, setReviewThreadHost } from '@/features/chat';

import { EMPTY_FILTER } from '../../model/filter';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { useReviewThreadHost, type UseReviewThreadHostOptions } from '../useReviewThreadHost';

const initialView = useReviewViewStore.getInitialState();
const view = () => useReviewViewStore.getState();

/** The column strip as the host sees it; an older strip cannot scroll to lines. */
function strip(withLines = true) {
  const handle: { scrollToPath: Mock; revealLines?: Mock } = { scrollToPath: vi.fn() };
  if (withLines) handle.revealLines = vi.fn();
  return { handle, ref: { current: handle } };
}

function setup(overrides: Partial<UseReviewThreadHostOptions> = {}, withLines = true) {
  const columns = strip(withLines);
  const onReference = vi.fn();
  const options: UseReviewThreadHostOptions = {
    reviewId: 'r1',
    snapshotId: 's2',
    headKind: 'commit',
    filter: EMPTY_FILTER,
    shownPaths: new Set(['src/a.rs', 'src/b.rs']),
    strip: columns.ref,
    onReference,
    ...overrides,
  };
  const hook = renderHook((props: UseReviewThreadHostOptions) => useReviewThreadHost(props), { initialProps: options });
  return { ...hook, options, strip: columns.handle, onReference };
}

beforeEach(() => {
  setReviewThreadHost(null);
  useReviewViewStore.setState(initialView, true);
});

describe('being the review Chat reads', () => {
  it('registers while the page is open, and goes when it closes', () => {
    const { unmount } = setup({ root: '/work/repo' });
    view().setFocusedPath('src/a.rs');
    expect(reviewFocusFor('r1')).not.toBeNull();
    expect(isReviewHostingRoot('/work/repo')).toBe(true);
    expect(isReviewHostingRoot('/work/other')).toBe(false);
    unmount();
    expect(reviewFocusFor('r1')).toBeNull();
    expect(isReviewHostingRoot('/work/repo')).toBe(false);
    // A reference clicked once the page is gone opens nothing, and does not throw.
    expect(() => revealInReview({ at: 'atCommit', commit: 'abc', path: 'src/a.rs' }, null)).not.toThrow();
    expect(() => revealOnDiskInReview('src/a.rs', null)).not.toThrow();
  });

  it('tells the turn where the reader is: the column, the lines, the columns on screen and the filter', () => {
    const filter = { ...EMPTY_FILTER, hideGenerated: true };
    setup({ filter });
    view().setFocusedPath('src/a.rs');
    view().setSelection({ path: 'src/a.rs', side: 'base', startLine: 11, lineCount: 2 });
    view().setVisiblePaths(['src/a.rs', 'src/b.rs']);
    expect(reviewFocusFor('r1')).toEqual({
      reviewId: 'r1',
      snapshotId: 's2',
      path: 'src/a.rs',
      side: 'base',
      selection: { start: 11, count: 2 },
      visiblePaths: ['src/a.rs', 'src/b.rs'],
      filter,
    });
  });

  it('reads the page as it is when the turn is sent, not as it was when the host was made', () => {
    const { rerender, options } = setup();
    view().setFocusedPath('src/a.rs');
    expect(reviewFocusFor('r1')).toMatchObject({ snapshotId: 's2' });
    rerender({ ...options, snapshotId: 's3' });
    expect(reviewFocusFor('r1')).toMatchObject({ snapshotId: 's3' });
  });

  it('tells nothing about another review, nor before the review has loaded', () => {
    const { rerender, options } = setup();
    view().setFocusedPath('src/a.rs');
    expect(reviewFocusFor('r2')).toBeNull();
    rerender({ ...options, snapshotId: null, headKind: null });
    expect(reviewFocusFor('r1')).toBeNull();
  });

  it('has nothing to tell when the reader is nowhere in particular', () => {
    setup();
    expect(reviewFocusFor('r1')).toBeNull();
  });

  it('allows reading isReviewHostingRoot during a React render and updates when root resolves', () => {
    const { rerender, options } = setup({ root: null });

    function StreamingConsumer({ root }: { root: string }) {
      const hosted = isReviewHostingRoot(root);
      return <div data-testid="hosted">{hosted ? 'yes' : 'no'}</div>;
    }

    const viewRender = render(<StreamingConsumer root="/work/repo" />);
    expect(screen.getByTestId('hosted')).toHaveTextContent('no');

    rerender({ ...options, root: '/work/repo' });
    viewRender.rerender(<StreamingConsumer root="/work/repo" />);
    expect(screen.getByTestId('hosted')).toHaveTextContent('yes');
  });
});

describe('a reference to a column on screen', () => {
  it('brings the lines into view, column and all, and marks them on the side named', () => {
    const { strip: columns, onReference } = setup();
    revealInReview({ at: 'inSnapshot', snapshotId: 's2', side: 'head', path: 'src/a.rs' }, { first: 11, last: 12 });
    // Showing lines moves to their column itself: a glide asked first would be cut short by it.
    expect(columns.scrollToPath).not.toHaveBeenCalled();
    expect(columns.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 11, 2);
    expect(view()).toMatchObject({
      focusedPath: 'src/a.rs',
      selection: { path: 'src/a.rs', side: 'head', startLine: 11, lineCount: 2 },
    });
    expect(onReference).not.toHaveBeenCalled();
  });

  it('marks a removed line on the base side', () => {
    const { strip: columns } = setup();
    revealInReview({ at: 'inSnapshot', snapshotId: 's2', side: 'base', path: 'src/b.rs' }, { first: 7, last: 7 });
    expect(columns.revealLines).toHaveBeenCalledWith('src/b.rs', 'base', 7, 1);
    expect(view().selection).toEqual({ path: 'src/b.rs', side: 'base', startLine: 7, lineCount: 1 });
  });

  it('only scrolls to the column for a reference to the whole file, leaving the reader\'s own lines', () => {
    const { strip: columns } = setup();
    view().setSelection({ path: 'src/b.rs', side: 'head', startLine: 1, lineCount: 1 });
    revealInReview({ at: 'inSnapshot', snapshotId: 's2', side: 'head', path: 'src/a.rs' }, null);
    expect(columns.scrollToPath).toHaveBeenCalledWith('src/a.rs');
    expect(columns.revealLines).not.toHaveBeenCalled();
    expect(view().selection).toEqual({ path: 'src/b.rs', side: 'head', startLine: 1, lineCount: 1 });
  });

  it('still scrolls to the column when the strip cannot scroll to lines', () => {
    const { strip: columns } = setup({}, false);
    revealInReview({ at: 'inSnapshot', snapshotId: 's2', side: 'head', path: 'src/a.rs' }, { first: 3, last: 4 });
    expect(columns.scrollToPath).toHaveBeenCalledWith('src/a.rs');
    expect(view().selection).toMatchObject({ startLine: 3, lineCount: 2 });
  });

  it('follows the files the strip shows now', () => {
    const { rerender, options, onReference } = setup();
    rerender({ ...options, shownPaths: new Set(['src/b.rs']) });
    revealInReview({ at: 'inSnapshot', snapshotId: 's2', side: 'head', path: 'src/a.rs' }, null);
    expect(onReference).toHaveBeenCalledTimes(1);
  });
});

describe('a reference to a version the strip has no column for', () => {
  it('opens a read-only column for an earlier round', () => {
    const { strip: columns, onReference } = setup();
    revealInReview({ at: 'inSnapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' }, { first: 3, last: 3 });
    expect(onReference).toHaveBeenCalledWith({
      source: { kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' },
      lines: { first: 3, last: 3 },
    });
    expect(columns.scrollToPath).not.toHaveBeenCalled();
    expect(view().selection).toBeNull();
  });

  it('opens a read-only column for a file at another commit', () => {
    const { onReference } = setup();
    revealInReview({ at: 'atCommit', commit: 'd4e5f6a', path: 'src/a.rs' }, null);
    expect(onReference).toHaveBeenCalledWith({ source: { kind: 'commit', commit: 'd4e5f6a', path: 'src/a.rs' }, lines: null });
  });

  it('opens nothing before the review has loaded', () => {
    const { onReference, strip: columns } = setup({ snapshotId: null, headKind: null });
    revealInReview({ at: 'atCommit', commit: 'd4e5f6a', path: 'src/a.rs' }, null);
    expect(onReference).not.toHaveBeenCalled();
    expect(columns.scrollToPath).not.toHaveBeenCalled();
  });
});

describe('a folder reference in the review\'s chat', () => {
  it('opens the head side of its column when the head is the working tree', () => {
    const { strip: columns } = setup({ headKind: 'worktree' });
    revealOnDiskInReview('src/b.rs', { first: 2, last: 5 });
    expect(columns.scrollToPath).not.toHaveBeenCalled();
    expect(columns.revealLines).toHaveBeenCalledWith('src/b.rs', 'head', 2, 4);
  });

  it('opens the file on disk, read-only, when the head is a commit', () => {
    const { onReference, strip: columns } = setup({ headKind: 'commit' });
    revealOnDiskInReview('src/b.rs', null);
    expect(onReference).toHaveBeenCalledWith({ source: { kind: 'disk', path: 'src/b.rs' }, lines: null });
    expect(columns.scrollToPath).not.toHaveBeenCalled();
  });

  it('opens the file on disk when it is not among the columns', () => {
    const { onReference } = setup({ headKind: 'worktree' });
    revealOnDiskInReview('README.md', { first: 1, last: 1 });
    expect(onReference).toHaveBeenCalledWith({ source: { kind: 'disk', path: 'README.md' }, lines: { first: 1, last: 1 } });
  });
});
