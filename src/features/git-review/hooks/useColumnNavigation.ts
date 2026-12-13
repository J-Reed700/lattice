import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';

import type * as Wire from '@/lib/bindings';

import { describeColumn, indexAtOffset, lastIndex, stepIndex } from '../model/columns';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { DiffViewHandle } from '../components/DiffView';
import type { ReviewAction } from '../model/keymap';

/** A scroll that has been quiet this long has landed. */
const SETTLE_MS = 140;
/** Beyond this distance, jump directly rather than animating across virtualised columns. */
const MAX_SMOOTH_PX = 1600;

/** How far the strip's scroll port is inset on the left, so a column lands clear of the file rail. */
function paddingStart(strip: HTMLElement): number {
  return Number.parseFloat(getComputedStyle(strip).scrollPaddingInlineStart) || 0;
}

/** A short step glides; a direct jump or reduced-motion setting lands in one step. */
function scrollStripTo(strip: HTMLElement, left: number, smooth: boolean): void {
  const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  if (smooth && !reduced && typeof strip.scrollTo === 'function') {
    strip.scrollTo({ left, behavior: 'smooth' });
  } else if (typeof strip.scrollTo === 'function') {
    strip.scrollTo({ left, behavior: 'auto' });
  } else {
    strip.scrollLeft = left;
  }
}

const sameList = (a: readonly unknown[], b: readonly unknown[]): boolean =>
  a.length === b.length && a.every((value, index) => value === b[index]);

export interface ColumnNavigationOptions {
  scrollerRef: RefObject<HTMLElement | null>;
  /** The columns, in the order the strip shows them. */
  files: readonly Pick<Wire.FileChangeDto, 'path' | 'status'>[];
  /** Where each column's slot starts, along the strip. */
  offsets: readonly number[];
  /** How wide the strip's content is: its end moves when the last column does, with no offset changing. */
  total: number;
  /** The diff view of a column that has one mounted. */
  diffOf: (path: string) => DiffViewHandle | undefined;
}

export interface ColumnNavigation {
  /** What a screen reader is told about the current column, as it changes. */
  announcement: string;
  /** The strip is moving: from the first scroll event until it has been quiet for a moment. */
  scrolling: boolean;
  /** Makes column `index` the current one and scrolls it to the strip's start: gliding, unless `smooth` is `false`. */
  goTo: (index: number, smooth?: boolean) => void;
  goToPath: (path: string, smooth?: boolean) => void;
  /** The current column: the focused one, else the one at the strip's left edge. */
  currentIndex: () => number;
  /** Runs a keyboard action that moves around; `false` for any other. */
  navigate: (action: ReviewAction) => boolean;
  /** For the strip's scroll event. */
  onScroll: () => void;
  /** For the reader's own scrolling (wheel, touch, a drag on the scrollbar). */
  onUserScroll: () => void;
}

/**
 * Moving around the column strip (design §12.2, §12.8): the keys that step
 * between columns and changes, and which column counts as the current one.
 *
 * The current column is the focused one in the store. A key moves it and
 * scrolls the strip to it; the reader's own scrolling moves it to whichever
 * column ends up at the strip's left edge, once the scroll has landed. A
 * scroll the strip made itself is not read that way: at the end of the strip
 * the last columns cannot reach the left edge, and the column asked for is
 * still the one to keep.
 *
 * The strip's own scrolls are a key's glide, and what follows a change of
 * layout. Columns change size and place under the reader (a mode, a width, an
 * order, a filter, a file marked viewed that folds), and the current column
 * must stay where it was: a layout effect puts it back at the edge when its
 * start moved, or when a key's scroll had not landed on the layout it was
 * aimed at. The browser's own clamp of a scroll that no longer fits is among
 * the scrolls that are not the reader's.
 */
export function useColumnNavigation({ scrollerRef, files, offsets, total, diffOf }: ColumnNavigationOptions): ColumnNavigation {
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const setFocusedPath = useReviewViewStore((state) => state.setFocusedPath);
  const [announcement, setAnnouncement] = useState('');
  const [scrolling, setScrolling] = useState(false);
  // The scroll under way is the strip's own, so where it lands is not the reader's choice.
  const ours = useRef(false);
  // A key asked for a column and the strip has not yet been seen to settle on it.
  const landing = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const lastLayout = useRef<{ paths: string[]; offsets: readonly number[]; total: number } | null>(null);

  const currentIndex = (): number => {
    const path = useReviewViewStore.getState().focusedPath;
    const found = files.findIndex((file) => file.path === path);
    if (found >= 0) return found;
    const strip = scrollerRef.current;
    return strip ? indexAtOffset(offsets, strip.scrollLeft + paddingStart(strip)) : 0;
  };

  const announce = (index: number) => {
    const file = files[index];
    if (file) setAnnouncement(describeColumn(file, index, files.length));
  };

  /**
   * Scrolls column `index` to the strip's start, unless it is there.
   * When `keepPending` is true (a layout-change adjustment), an early return
   * leaves `ours` and the settle timer intact so the browser's async scroll
   * clamp event is still recognized as ours rather than as the reader scrolling.
   */
  const moveTo = (index: number, smooth: boolean, keepPending = false) => {
    const strip = scrollerRef.current;
    if (!strip) return;
    const rawLeft = Math.max(0, (offsets[index] ?? 0) - paddingStart(strip));
    const maxLeft = strip.scrollWidth > strip.clientWidth ? strip.scrollWidth - strip.clientWidth : Number.POSITIVE_INFINITY;
    const targetLeft = Math.min(rawLeft, maxLeft);
    if (Math.abs(strip.scrollLeft - targetLeft) < 1) {
      delete strip.dataset.jumping;
      if (!keepPending) {
        clearTimeout(timer.current);
        ours.current = false;
        landing.current = false;
        setScrolling(false);
      }
      return;
    }
    const maxSmooth = Math.max(strip.clientWidth * 1.5, MAX_SMOOTH_PX);
    const shouldSmooth = smooth && Math.abs(targetLeft - strip.scrollLeft) <= maxSmooth;
    ours.current = true;
    strip.dataset.jumping = 'true';
    clearTimeout(timer.current);
    timer.current = setTimeout(() => latest.current.settle(), SETTLE_MS);
    scrollStripTo(strip, rawLeft, shouldSmooth);
  };

  const goTo = (index: number, smooth = true) => {
    const file = files[index];
    if (!file) return;
    setFocusedPath(file.path);
    announce(index);
    landing.current = true;
    moveTo(index, smooth);
  };

  const settle = () => {
    clearTimeout(timer.current);
    setScrolling(false);
    const strip = scrollerRef.current;
    if (strip) delete strip.dataset.jumping;
    if (ours.current) {
      ours.current = false;
      landing.current = false;
      return;
    }
    if (!strip) return;
    const index = indexAtOffset(offsets, strip.scrollLeft + paddingStart(strip));
    const file = files[index];
    if (!file || file.path === useReviewViewStore.getState().focusedPath) return;
    setFocusedPath(file.path);
    announce(index);
  };

  // The effects below call what this render made, whichever render they were set up in.
  const latest = useRef({ settle, moveTo });
  useLayoutEffect(() => {
    latest.current = { settle, moveTo };
  });

  // The layout changed under the reader: keep the current column at the edge, and call the scrolls that follow ours.
  useLayoutEffect(() => {
    const before = lastLayout.current;
    const paths = files.map((file) => file.path);
    lastLayout.current = { paths, offsets, total };
    if (!before || (before.total === total && sameList(before.paths, paths) && sameList(before.offsets, offsets))) return;
    const path = useReviewViewStore.getState().focusedPath;
    const index = path === null ? -1 : paths.indexOf(path);
    const was = path === null ? -1 : before.paths.indexOf(path);
    const moved = was < 0 || before.offsets[was] !== offsets[index];
    ours.current = true;
    // The browser scrolls only what no longer fits, so a layout change may be followed by no scroll at all, and
    // then nothing would call this one ours and done: the reader's next scroll would be read as ours.
    clearTimeout(timer.current);
    timer.current = setTimeout(() => latest.current.settle(), SETTLE_MS);
    if (index >= 0 && (landing.current || moved)) latest.current.moveTo(index, false, true);
  }, [files, offsets, total]);

  // Something is always current while there are columns, and the strip is at it.
  useEffect(() => {
    const first = files[0];
    if (!first || files.some((file) => file.path === focusedPath)) return;
    setFocusedPath(first.path);
    latest.current.moveTo(0, false);
  }, [files, focusedPath, setFocusedPath]);

  // `scrollend` says a scroll landed as soon as it has, where the browser has it.
  useEffect(() => {
    const strip = scrollerRef.current;
    if (!strip) return;
    const landed = () => latest.current.settle();
    strip.addEventListener('scrollend', landed);
    return () => {
      strip.removeEventListener('scrollend', landed);
      clearTimeout(timer.current);
    };
  }, [scrollerRef]);

  const onScroll = useCallback(() => {
    setScrolling(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => latest.current.settle(), SETTLE_MS);
  }, []);

  const onUserScroll = useCallback(() => {
    ours.current = false;
    landing.current = false;
    const strip = scrollerRef.current;
    if (strip) delete strip.dataset.jumping;
  }, [scrollerRef]);

  const navigate = (action: ReviewAction): boolean => {
    const count = files.length;
    if (count === 0) return false;
    const current = currentIndex();
    const diff = diffOf(files[current]?.path ?? '');
    switch (action) {
      case 'nextColumn':
        goTo(stepIndex(current, 1, count));
        return true;
      case 'prevColumn':
        goTo(stepIndex(current, -1, count));
        return true;
      case 'firstColumn':
        goTo(0);
        return true;
      case 'lastColumn':
        goTo(lastIndex(count));
        return true;
      case 'nextChange':
        diff?.goToChange(1);
        return true;
      case 'prevChange':
        diff?.goToChange(-1);
        return true;
      case 'pageDown':
        diff?.scrollPage(1);
        return true;
      case 'pageUp':
        diff?.scrollPage(-1);
        return true;
      default:
        return false;
    }
  };

  // Clicking a file in the rail or following a link jumps directly so a large worktree never glides across virtualised slots.
  const goToPath = (path: string, smooth = false) => goTo(files.findIndex((file) => file.path === path), smooth);

  return { announcement, scrolling, goTo, goToPath, currentIndex, navigate, onScroll, onUserScroll };
}
