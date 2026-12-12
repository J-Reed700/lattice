import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';

import { isMacOS } from '@/config/shortcuts';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import './columns.css';
import { FileColumn, type ColumnChoices } from './FileColumn';
import { useAcceptDrafts, useDiscussions, useDismissDrafts } from '../api/discussions';
import { usePrefetchFileDiff, useSetViewed } from '../api/queries';
import { COMPOSER_BLOCK } from '../hooks/useColumnDiscussions';
import { useColumnNavigation } from '../hooks/useColumnNavigation';
import { readsItsOwnKeys } from '../hooks/useReviewKeys';
import {
  columnWidth,
  defaultColumnPx,
  directoryOf,
  dividersBefore,
  isComparing,
  layoutColumns,
  nextUnviewedIndex,
  orderColumns,
  WIDTH_STEP_PX,
} from '../model/columns';
import {
  discussionOrder,
  draftsOf,
  groupByColumn,
  holdsSide,
  isOpen,
  neighbour,
  NOT_THIS_FILES_LINES,
} from '../model/discussions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { MIN_COLUMN_PX, useReviewViewStore } from '../stores/reviewViewStore';

import type { DiffViewHandle, DiffViewMemory } from './DiffView';
import type { ReviewAction } from '../model/keymap';

/** What the page asks of the strip (design §12.8). */
export interface ColumnStripHandle {
  /** Runs a strip action (column and change navigation, viewed, collapse, width, first and last). `false` if the strip doesn't handle it. */
  handle: (action: ReviewAction) => boolean;
  scrollToPath: (path: string) => void;
}

/** What "ask the chat" is about: the file the reader is in and, if they picked lines, which (design §12.8, §10.3). */
export interface AskChatFocus {
  path: string;
  side: 'base' | 'head';
  selection: { start: number; count: number } | null;
}

export interface ColumnStripProps {
  /** `review.snapshot.id` is the snapshot the files belong to. */
  review: Wire.GitReviewDto;
  /** Already filtered by the backend, in tree order. */
  files: Wire.FileChangeDto[];
  /** ⌘↵: the reader asks the chat about where they are. Without it the key does nothing. */
  onAskChat?: (focus: AskChatFocus) => void;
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
export function ColumnStrip({ review, files, onAskChat, ref }: ColumnStripProps) {
  const reviewId = review.id;
  const snapshotId = review.snapshot.id;
  // A file can be compared with an earlier round once there is one, whatever the heads are: a round made from the
  // files on disk kept the versions it read, and the backend says so in words when it did not keep one.
  const latestRound = review.latestSequence > 1 ? review.latestSequence : undefined;
  const prefetch = usePrefetchFileDiff();
  const setViewed = useSetViewed();
  const acceptDrafts = useAcceptDrafts();
  const dismissDrafts = useDismissDrafts();
  const discussions = useDiscussions(reviewId);
  const hideResolved = useDiscussionViewStore((state) => state.hideResolved);
  const focusedDiscussion = useDiscussionViewStore((state) => state.focusedDiscussion);
  const folds = useDiscussionViewStore((state) => state.folds);
  const openComposer = useDiscussionViewStore((state) => state.openComposer);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setBand = useDiscussionViewStore((state) => state.setBand);
  const setFocusedDiscussion = useDiscussionViewStore((state) => state.setFocusedDiscussion);
  const requestReveal = useDiscussionViewStore((state) => state.requestReveal);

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
  const setVisiblePaths = useReviewViewStore((state) => state.setVisiblePaths);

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
  // By column, not by the path a discussion is anchored under: a renamed file's base lines are anchored under its old name.
  const byColumn = useMemo(() => groupByColumn(columns, discussions.data ?? []), [columns, discussions.data]);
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
  const virtualItems = virtualizer.getVirtualItems();

  // The columns on screen, which the chat is told about with each turn: those in view, not the ones kept mounted beside them.
  const firstShown = virtualizer.range?.startIndex ?? virtualItems[0]?.index ?? 0;
  const lastShown = virtualizer.range?.endIndex ?? virtualItems[virtualItems.length - 1]?.index ?? -1;
  useEffect(() => {
    setVisiblePaths(paths.slice(firstShown, lastShown + 1));
  }, [firstShown, lastShown, paths, setVisiblePaths]);

  // The discussions are the session's of this review: what was folded or being written is not the next one's.
  const resetDiscussions = useDiscussionViewStore((state) => state.resetSession);
  useEffect(() => {
    resetDiscussions();
    return resetDiscussions;
  }, [resetDiscussions, reviewId]);
  const discussionsError = discussions.isError ? discussions.error.message : null;
  useEffect(() => {
    if (discussionsError !== null) toast.error("Couldn't read the discussions", { message: discussionsError });
  }, [discussionsError]);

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

  /** Whether the column shows its file since an earlier round, whose lines no discussion is on. */
  const comparing = (path: string): boolean =>
    isComparing(choices.current.get(`${snapshotId}|${path}`)?.since ?? null, latestRound);

  /** `c`: a discussion on the lines picked, or on the change the reader is at. */
  const comment = (): boolean => {
    const { selection: picked, focusedPath: current } = useReviewViewStore.getState();
    const target = picked ?? (current === null ? null : diffs.current.get(current)?.currentChange() ?? null);
    if (!target || !paths.includes(target.path)) {
      toast.info('Pick the lines to comment on', {
        message: 'Click line numbers to pick lines, or move to a change with j, then press c.',
      });
      return true;
    }
    if (comparing(target.path)) {
      toast.info('Go back to this round to comment', {
        message: 'This column shows the file since an earlier round, and those lines are not the round’s.',
      });
      return true;
    }
    const file = columns.find((column) => column.path === target.path);
    if (file && !holdsSide(file.status, target.side)) {
      toast.info(NOT_THIS_FILES_LINES.title, { message: NOT_THIS_FILES_LINES.message });
      return true;
    }
    if (target.path !== current) navigation.goToPath(target.path);
    setSelection(target);
    openComposer(target);
    // The lines may have scrolled out of their column: the composer is where the reader writes next.
    requestReveal(COMPOSER_BLOCK);
    return true;
  };

  /** `n` and `p`: the next or previous discussion, across columns, unfolding what holds it. */
  const walk = (direction: 1 | -1): boolean => {
    // A column that shows another round's changes draws none of its discussions, so there is nothing there to walk to.
    const order = discussionOrder(
      paths.filter((path) => !comparing(path)),
      byColumn,
      hideResolved,
    );
    const next = neighbour(order, focusedDiscussion, direction, focusedPath, paths);
    if (!next) return false;
    const file = columns.find((column) => column.path === next.path);
    if (file && folded.has(next.path)) toggleFold(file);
    const target = byColumn.get(next.path)?.find((discussion) => discussion.id === next.id);
    if (target && !isOpen(folds, target)) setFold(next.id, true);
    if (next.outdated) setBand(next.path, true);
    setFocusedDiscussion(next.id);
    navigation.goToPath(next.path);
    requestReveal(next.id);
    return true;
  };

  /** `a` and `d`: the drafts in the discussion the reader is at; there is nothing to do where it has none. */
  const settleDrafts = (settle: (args: { reviewId: string; commentIds: string[] }) => void): boolean => {
    const target = (discussions.data ?? []).find((discussion) => discussion.id === focusedDiscussion);
    const commentIds = target ? draftsOf(target).map((draft) => draft.id) : [];
    if (commentIds.length === 0) return false;
    settle({ reviewId, commentIds });
    return true;
  };

  /** ⌘↵: the chat is asked about the lines picked, or else the file the reader is in. */
  const ask = (): boolean => {
    if (!onAskChat) return false;
    const { selection: picked, focusedPath: current } = useReviewViewStore.getState();
    if (picked) {
      onAskChat({ path: picked.path, side: picked.side, selection: { start: picked.startLine, count: picked.lineCount } });
      return true;
    }
    if (current === null) return false;
    onAskChat({ path: current, side: 'head', selection: null });
    return true;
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
      case 'comment':
        return comment();
      case 'nextDiscussion':
        return walk(1);
      case 'prevDiscussion':
        return walk(-1);
      case 'acceptDraft':
        return settleDrafts(acceptDrafts.mutate);
      case 'dismissDraft':
        return settleDrafts(dismissDrafts.mutate);
      case 'askChat':
        return ask();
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
          {virtualItems.map(({ index }) => {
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
                  discussions={byColumn.get(path)}
                  latestRound={latestRound}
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
