import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';

import { isMacOS } from '@/config/shortcuts';
import type * as Wire from '@/lib/bindings';

import './columns.css';
import { FileColumn, type ColumnChoices } from './FileColumn';
import { usePrefetchFileDiff, useSetViewed } from '../api/queries';
import { useColumnNavigation } from '../hooks/useColumnNavigation';
import { readsItsOwnKeys } from '../hooks/useReviewKeys';
import {
  columnWidth,
  defaultColumnPx,
  directoryOf,
  dividersBefore,
  layoutColumns,
  nextUnviewedIndex,
  orderColumns,
  WIDTH_STEP_PX,
} from '../model/columns';
import { MIN_COLUMN_PX, useReviewViewStore } from '../stores/reviewViewStore';

import type { DiffViewHandle, DiffViewMemory } from './DiffView';
import type { ReviewAction } from '../model/keymap';

/** What the page asks of the strip (design §12.8). */
export interface ColumnStripHandle {
  /** Runs a strip action (column and change navigation, viewed, collapse, width, first and last). `false` if the strip doesn't handle it. */
  handle: (action: ReviewAction) => boolean;
  scrollToPath: (path: string) => void;
}

export interface ColumnStripProps {
  /** `review.snapshot.id` is the snapshot the files belong to. */
  review: Wire.GitReviewDto;
  /** Already filtered by the backend, in tree order. */
  files: Wire.FileChangeDto[];
  ref?: Ref<ColumnStripHandle>;
}

/** How many of the columns after the current one are fetched before they are moved to. */
const PREFETCH_AHEAD = 2;

/**
 * The column strip (design §12.2): one column per changed file, side by side,
 * scrolling sideways and snapping to a column's start. Only the columns near
 * the screen are mounted, and so hold a CodeMirror each. The strip owns what
 * the keys act on (the current column, viewed, collapsed, widths); the page
 * gives it the review and the files and forwards the keys it does not read
 * itself.
 */
export function ColumnStrip({ review, files, ref }: ColumnStripProps) {
  const reviewId = review.id;
  const snapshotId = review.snapshot.id;
  const prefetch = usePrefetchFileDiff();
  const setViewed = useSetViewed();

  const mode = useReviewViewStore((state) => state.diffMode);
  const wrap = useReviewViewStore((state) => state.wrap);
  const options = useReviewViewStore((state) => state.diffOptions);
  const defaultWidth = useReviewViewStore((state) => state.defaultWidth);
  const columnOrder = useReviewViewStore((state) => state.columnOrder);
  const autoCollapseViewed = useReviewViewStore((state) => state.autoCollapseViewed);
  const widths = useReviewViewStore((state) => state.columnWidths[reviewId]);
  const collapsed = useReviewViewStore((state) => state.collapsed);
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const selection = useReviewViewStore((state) => state.selection);
  const setColumnWidth = useReviewViewStore((state) => state.setColumnWidth);
  const toggleCollapsed = useReviewViewStore((state) => state.toggleCollapsed);
  const setFocusedPath = useReviewViewStore((state) => state.setFocusedPath);
  const setSelection = useReviewViewStore((state) => state.setSelection);

  const scrollerRef = useRef<HTMLDivElement>(null);
  // A mounted column's diff view, and what an unmounted column left behind (§12.7).
  const diffs = useRef(new Map<string, DiffViewHandle>());
  const memories = useRef(new Map<string, DiffViewMemory>());
  const choices = useRef(new Map<string, ColumnChoices>());
  const [stripPx, setStripPx] = useState(0);
  // The width of the column being dragged, until it is let go.
  const [dragged, setDragged] = useState<{ path: string; px: number } | null>(null);
  // Viewed columns the reader opened though viewed ones fold by themselves.
  const [reopened, setReopened] = useState<ReadonlySet<string>>(new Set());

  const columns = useMemo(() => orderColumns(files, columnOrder), [files, columnOrder]);
  const paths = useMemo(() => columns.map((file) => file.path), [columns]);
  // A directory change is a divider in tree order; in any other order it would be on every column.
  const dividers = useMemo(
    () => (columnOrder === 'tree' ? dividersBefore(paths) : paths.map(() => false)),
    [columnOrder, paths],
  );
  const folded = useMemo(
    () =>
      new Set(
        columns
          .filter(
            (file) =>
              collapsed[file.path] === true || (autoCollapseViewed && file.viewed === 'yes' && !reopened.has(file.path)),
          )
          .map((file) => file.path),
      ),
    [autoCollapseViewed, collapsed, columns, reopened],
  );
  const defaultPx = defaultColumnPx(defaultWidth, mode, stripPx);
  const layout = useMemo(
    () =>
      layoutColumns({
        paths,
        dividers,
        isCollapsed: (path) => folded.has(path),
        widthOf: (path) => (dragged?.path === path ? dragged.px : columnWidth(widths, path, defaultPx)),
      }),
    [defaultPx, dividers, dragged, folded, paths, widths],
  );

  useLayoutEffect(() => {
    const strip = scrollerRef.current;
    if (!strip) return;
    const measure = () => setStripPx(strip.clientWidth);
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(strip);
    return () => observer.disconnect();
  }, []);

  const getItemKey = useCallback((index: number) => paths[index] ?? index, [paths]);
  const virtualizer = useVirtualizer({
    count: columns.length,
    horizontal: true,
    overscan: 2,
    getScrollElement: () => scrollerRef.current,
    estimateSize: (index) => layout.sizes[index] ?? MIN_COLUMN_PX,
    getItemKey,
  });
  // The sizes are ours: a changed layout is told to the virtualizer, which does not measure columns itself.
  useLayoutEffect(() => {
    virtualizer.measure();
  }, [virtualizer, layout]);

  const navigation = useColumnNavigation({
    scrollerRef,
    files: columns,
    offsets: layout.offsets,
    total: layout.total,
    diffOf: (path) => diffs.current.get(path),
  });

  // The columns after the current one are fetched as it becomes current, so moving right never waits. The columns
  // a long jump passes are not: they mount, and fetch only if the strip stops with them on it (`load` below).
  const currentIndex = Math.max(0, paths.indexOf(focusedPath ?? ''));
  useEffect(() => {
    for (const file of columns.slice(currentIndex + 1, currentIndex + 1 + PREFETCH_AHEAD)) {
      if (!folded.has(file.path) && file.status !== 'submodule') {
        void prefetch({ reviewId, snapshotId, path: file.path, options });
      }
    }
  }, [columns, currentIndex, folded, options, prefetch, reviewId, snapshotId]);

  // What was kept for a round that has been replaced can never be shown again.
  useEffect(() => {
    const current = `${snapshotId}|`;
    for (const key of choices.current.keys()) if (!key.startsWith(current)) choices.current.delete(key);
    memories.current.clear();
  }, [snapshotId]);

  // Find opens in the current column from anywhere on the page, unless something else reads keys itself.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.shiftKey) return;
      // The command key alone, as the keymap reads it: ⌘⌃F is the system's.
      const command = isMacOS() ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!command || event.key.toLowerCase() !== 'f' || readsItsOwnKeys(event.target)) return;
      const path = useReviewViewStore.getState().focusedPath;
      const diff = path === null ? undefined : diffs.current.get(path);
      if (!diff) return;
      event.preventDefault();
      diff.openSearch();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const reopen = (path: string, open: boolean) =>
    setReopened((current) => {
      if (current.has(path) === open) return current;
      const next = new Set(current);
      if (open) next.add(path);
      else next.delete(path);
      return next;
    });

  /** Folds or unfolds a column. A viewed one that folded itself is unfolded by remembering it, not by a flag. */
  const toggleFold = (file: Wire.FileChangeDto) => {
    const flagged = collapsed[file.path] === true;
    if (folded.has(file.path)) {
      if (flagged) toggleCollapsed(file.path);
      if (autoCollapseViewed && file.viewed === 'yes') reopen(file.path, true);
    } else {
      reopen(file.path, false);
      if (!flagged) toggleCollapsed(file.path);
    }
  };

  /** Marks the file viewed, or clears it; a file just viewed moves the reader on to the next one not yet viewed. */
  const toggleViewed = (file: Wire.FileChangeDto, index: number) => {
    const viewed = file.viewed !== 'yes';
    setViewed.mutate({ reviewId, snapshotId, path: file.path, viewed });
    reopen(file.path, false);
    if (!viewed) return;
    const next = nextUnviewedIndex(columns, index);
    if (next !== null) navigation.goTo(next);
  };

  const resize = (path: string, px: number, commit: boolean) => {
    if (commit) {
      setDragged(null);
      setColumnWidth(reviewId, path, px);
    } else {
      setDragged({ path, px });
    }
  };

  const handle = (action: ReviewAction): boolean => {
    const index = navigation.currentIndex();
    const file = columns[index];
    if (!file) return false;
    switch (action) {
      case 'toggleViewed':
        toggleViewed(file, index);
        return true;
      case 'toggleCollapse':
        toggleFold(file);
        return true;
      case 'narrower':
      case 'wider': {
        const own = layout.widths[index];
        if (own !== undefined && !folded.has(file.path)) {
          setColumnWidth(reviewId, file.path, own + (action === 'wider' ? WIDTH_STEP_PX : -WIDTH_STEP_PX));
        }
        return true;
      }
      default:
        return navigation.navigate(action);
    }
  };
  useImperativeHandle(ref, () => ({ handle, scrollToPath: navigation.goToPath }));

  return (
    <div className="review-strip">
      <div
        ref={scrollerRef}
        role="region"
        aria-label="Changed files"
        className="review-strip__scroller"
        onScroll={navigation.onScroll}
        onWheel={navigation.onUserScroll}
        // A press on the scrollbar is the reader scrolling; a press in a column is not.
        onPointerDown={(event) => {
          if (event.target === event.currentTarget) navigation.onUserScroll();
        }}
        onTouchStart={navigation.onUserScroll}
      >
        <div className="review-strip__track" style={{ width: layout.total }}>
          {virtualizer.getVirtualItems().map(({ index }) => {
            const file = columns[index];
            if (!file) return null;
            const path = file.path;
            const choiceKey = `${snapshotId}|${path}`;
            return (
              <div key={path} className="review-slot" style={{ left: layout.offsets[index], width: layout.sizes[index] }}>
                {layout.dividers[index] && (
                  <div className="review-divider" aria-hidden="true" title={directoryOf(path) || 'Top level'}>
                    <span className="review-divider__name">{directoryOf(path) || '/'}</span>
                  </div>
                )}
                <FileColumn
                  file={file}
                  reviewId={reviewId}
                  snapshotId={snapshotId}
                  root={review.root}
                  width={layout.widths[index] ?? MIN_COLUMN_PX}
                  collapsed={folded.has(path)}
                  focused={path === focusedPath}
                  mode={mode}
                  wrap={wrap}
                  options={options}
                  selection={selection}
                  load={!navigation.scrolling}
                  memory={memories.current.get(path) ?? null}
                  onMemory={(memory) => memories.current.set(path, memory)}
                  choices={choices.current.get(choiceKey)}
                  onChoices={(next) => choices.current.set(choiceKey, next)}
                  onSelect={setSelection}
                  onToggleViewed={() => toggleViewed(file, index)}
                  onToggleCollapse={() => toggleFold(file)}
                  onResize={(px, commit) => resize(path, px, commit)}
                  onFocus={() => setFocusedPath(path)}
                  diffRef={(diff) => {
                    if (diff) diffs.current.set(path, diff);
                    else diffs.current.delete(path);
                  }}
                />
              </div>
            );
          })}
        </div>
      </div>
      <p role="status" aria-live="polite" aria-atomic="true" className="sr-only">
        {navigation.announcement}
      </p>
    </div>
  );
}
