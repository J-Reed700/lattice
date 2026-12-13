import type { ReactNode } from 'react';

import { renderHook } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';

import { fileFixture } from '../../__tests__/fixtures';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { useOpenAtFile, type OpenAtFileOptions } from '../useOpenAtFile';

const strip = { handle: vi.fn(), scrollToPath: vi.fn(), revealLines: vi.fn() };
const FILES = [fileFixture('src/a.rs'), fileFixture('src/gone.rs', { status: 'deleted' })];

function Where() {
  const { search } = useLocation();
  return <output data-testid="search">{search}</output>;
}

function open(search: string, over: Partial<OpenAtFileOptions> = {}) {
  const options: OpenAtFileOptions = {
    ready: true,
    readsDisk: true,
    stale: false,
    refreshing: false,
    refresh: vi.fn(),
    files: FILES,
    strip: { current: strip },
    ...over,
  };
  const wrapper = ({ children }: { children: ReactNode }) => (
    <MemoryRouter initialEntries={[`/review?review=r1${search}`]}>
      {children}
      <Where />
    </MemoryRouter>
  );
  const view = renderHook((props: OpenAtFileOptions) => useOpenAtFile(props), { wrapper, initialProps: options });
  return { ...view, options };
}

const searchOf = () => document.querySelector('[data-testid="search"]')?.textContent;
const titles = () => useToastStore.getState().toasts.map((toast) => toast.title);

beforeEach(() => {
  strip.scrollToPath.mockReset();
  strip.revealLines.mockReset();
  useReviewViewStore.setState(useReviewViewStore.getInitialState(), true);
  useToastStore.setState({ toasts: [] });
});

describe('useOpenAtFile', () => {
  it('focuses the file and brings the line to the middle, on the new version’s side', () => {
    open('&path=src%2Fa.rs&line=12');
    expect(useReviewViewStore.getState().focusedPath).toBe('src/a.rs');
    expect(strip.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 12, 1);
  });

  it('goes to the top of the file when no line came with it, without a glide', () => {
    open('&path=src%2Fa.rs');
    expect(strip.scrollToPath).toHaveBeenCalledWith('src/a.rs', false);
    expect(strip.revealLines).not.toHaveBeenCalled();
  });

  it('takes a line that is not a positive number for none', () => {
    open('&path=src%2Fa.rs&line=0');
    expect(strip.scrollToPath).toHaveBeenCalledWith('src/a.rs', false);
  });

  it('shows the lines of a deleted file on the side that has them', () => {
    open('&path=src%2Fgone.rs&line=3');
    expect(strip.revealLines).toHaveBeenCalledWith('src/gone.rs', 'base', 3, 1);
  });

  it('uses the two parameters up, so a reload does not move the reader again', () => {
    open('&path=src%2Fa.rs&line=12');
    expect(searchOf()).toBe('?review=r1');
  });

  it('says so when the file has no changes in the review, and uses the parameters up all the same', () => {
    open('&path=docs%2Fother.md&line=2');
    expect(titles()).toEqual(['docs/other.md has no changes in this review']);
    expect(strip.revealLines).not.toHaveBeenCalled();
    expect(searchOf()).toBe('?review=r1');
  });

  it('distinguishes filter-hidden changes and offers Clear filter when hiddenCount > 0', () => {
    const onClearFilter = vi.fn();
    open('&path=docs%2Fother.md&line=2', { hiddenCount: 3, onClearFilter });
    const [toast] = useToastStore.getState().toasts;
    expect(toast?.title).toBe('docs/other.md is not in the filtered changes');
    expect(toast?.message).toBe('3 changed files are hidden by the active filter.');
    toast?.action?.onClick();
    expect(onClearFilter).toHaveBeenCalledTimes(1);
  });

  it('does nothing without a path, and waits until the files are on screen', () => {
    open('&line=4');
    expect(strip.revealLines).not.toHaveBeenCalled();
    expect(searchOf()).toBe('?review=r1&line=4');
    const waiting = open('&path=src%2Fa.rs', { ready: false });
    expect(strip.scrollToPath).not.toHaveBeenCalled();
    waiting.rerender({ ...waiting.options, ready: true });
    expect(strip.scrollToPath).toHaveBeenCalledWith('src/a.rs', false);
  });

  describe('for a review of the files on disk', () => {
    it('reads the round again first when it has fallen behind, once, and shows the file when it is current', () => {
      const refresh = vi.fn();
      const { rerender, options } = open('&path=src%2Fa.rs&line=2', { stale: true, refresh });
      expect(refresh).toHaveBeenCalledTimes(1);
      expect(strip.revealLines).not.toHaveBeenCalled();
      // The read is under way.
      rerender({ ...options, stale: true, refreshing: true, refresh });
      expect(refresh).toHaveBeenCalledTimes(1);
      expect(strip.revealLines).not.toHaveBeenCalled();
      rerender({ ...options, stale: false, refreshing: false, refresh });
      expect(refresh).toHaveBeenCalledTimes(1);
      expect(strip.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 2, 1);
    });

    it('does not ask a second time when the round is still behind after it was read', () => {
      const refresh = vi.fn();
      const { rerender, options } = open('&path=src%2Fa.rs', { stale: true, refresh });
      rerender({ ...options, stale: true, refreshing: false, refresh });
      expect(refresh).toHaveBeenCalledTimes(1);
      expect(strip.scrollToPath).not.toHaveBeenCalled();
    });
  });

  it('does not read a round of commits again, which the disk cannot have moved under', () => {
    const refresh = vi.fn();
    open('&path=src%2Fa.rs', { stale: true, readsDisk: false, refresh });
    expect(refresh).not.toHaveBeenCalled();
    expect(strip.scrollToPath).toHaveBeenCalledWith('src/a.rs', false);
  });
});
