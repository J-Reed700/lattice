import { type CSSProperties, useCallback, useEffect, useEffectEvent, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';

import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import './columns.css';
import { createColumnKeep, type ColumnKeep } from './columnKeep';
import { ColumnStripSlot } from './ColumnStripSlot';
import { useDiscussions } from '../api/discussions';
import { usePrefetchFileDiff } from '../api/queries';
import { useColumnNavigation } from '../hooks/useColumnNavigation';
import { useColumnStripActions } from '../hooks/useColumnStripActions';
import { sameSelection } from '../model/anchors';
import { columnWidth, defaultColumnPx, dividersBefore, layoutColumns, orderColumns } from '../model/columns';
import { defaultViewModeFor, isSingleDocumentReview } from '../model/contentKind';
import { groupByColumn } from '../model/discussions';
import { focusColumnPx, opensUnchangedLines, type ZoomLevel } from '../model/zoom';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { MIN_COLUMN_PX, useReviewViewStore } from '../stores/reviewViewStore';

import type { DiffViewHandle } from './DiffView';
import type { DomainComparisonSpecDto } from '../api/reviewTypes';
import type { ReviewAction } from '../model/keymap';

/** What the page asks of the strip (design §12.8). */
export interface ColumnStripHandle {
  /** Runs a strip action (column and change navigation, viewed, collapse, width, first and last). `false` if the strip doesn't handle it. */
  handle: (action: ReviewAction) => boolean;
  /** Scrolls to a column; it glides unless `smooth` is `false`, as the strip's own scrubbing and a first arrival ask. */
  scrollToPath: (path: string, smooth?: boolean) => void;
  /** Picks lines of a column, brings them to the middle and opens the run of unchanged lines that holds them. */
  revealLines: (path: string, side: 'base' | 'head', startLine: number, lineCount: number) => void;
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
  /** How close the reader is: the strip shows its columns side by side, and focus shows the current one across its whole width. */
  zoom?: ZoomLevel;
  /** The page of the change request the review is linked to, which a copied link carries. */
  changeRequestUrl?: string | null;
  /** Held by the page when the strip is to be brought back as it was; the strip keeps its own otherwise. */
  keep?: ColumnKeep;
  ref?: Ref<ColumnStripHandle>;
}

/** How many of the columns after the current one are fetched before they are moved to. */
const PREFETCH_AHEAD = 2;
const NO_DISCUSSIONS: readonly Wire.DiscussionDto[] = [];

/**
 * The column strip (design §12.2): one column per changed file, side by side,
 * scrolling sideways and snapping to a column's start. Only the columns near
 * the screen are mounted, and so hold a CodeMirror each. The strip owns what
 * the keys act on (the current column, viewed, collapsed, widths); the page
 * gives it the review and the files and forwards the keys it does not read
 * itself.
 */
export function ColumnStrip({ review, files, onAskChat, zoom = 'strip', changeRequestUrl = null, keep, ref }: ColumnStripProps) {
  const reviewId = review.id;
  const snapshotId = review.snapshot.id;
  // A file can be compared with an earlier round once there is one, whatever the heads are: a round made from the
  // files on disk kept the versions it read, and the backend says so in words when it did not keep one.
  const latestRound = review.latestSequence > 1 ? review.latestSequence : undefined;
  const prefetch = usePrefetchFileDiff();
  const discussions = useDiscussions(reviewId);
  const asking = useDiscussionViewStore((state) => state.asking);
  const closeAsk = useDiscussionViewStore((state) => state.closeAsk);

  const mode = useReviewViewStore((state) => state.diffMode);
  const reviewModeOverride = useReviewViewStore((state) => state.reviewModes[reviewId]);
  const wrap = useReviewViewStore((state) => state.wrap);
  const options = useReviewViewStore((state) => state.diffOptions);
  const defaultWidth = useReviewViewStore((state) => state.defaultWidth);
  const columnOrder = useReviewViewStore((state) => state.columnOrder);
  const autoCollapseViewed = useReviewViewStore((state) => state.autoCollapseViewed);
  const widths = useReviewViewStore((state) => state.columnWidths[reviewId]);
  const collapsed = useReviewViewStore((state) => state.collapsed);
  const reopened = useReviewViewStore((state) => state.reopened);
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const selection = useReviewViewStore((state) => state.selection);
  const setVisiblePaths = useReviewViewStore((state) => state.setVisiblePaths);

  const scrollerRef = useRef<HTMLDivElement>(null);
  // A mounted column's diff view, and what an unmounted column left behind (§12.7).
  const diffs = useRef(new Map<string, DiffViewHandle>());
  const [ownKeep] = useState(createColumnKeep);
  const activeKeep = keep ?? ownKeep;
  const { memories, choices } = activeKeep;
  const [stripPx, setStripPx] = useState(0);
  // The width of the column being dragged, until it is let go.
  const [dragged, setDragged] = useState<{ path: string; px: number } | null>(null);

  const columns = useMemo(() => orderColumns(files, columnOrder), [files, columnOrder]);
  const paths = useMemo(() => columns.map((file) => file.path), [columns]);
  const discussionsData = discussions.data ?? NO_DISCUSSIONS;
  // By column, not by the path a discussion is anchored under: a renamed file's base lines are anchored under its old name.
  const byColumn = useMemo(() => groupByColumn(columns, discussionsData), [columns, discussionsData]);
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
              collapsed[file.path] === true || (autoCollapseViewed && file.viewed === 'yes' && reopened[file.path] !== true),
          )
          .map((file) => file.path),
      ),
    [autoCollapseViewed, collapsed, columns, reopened],
  );
  // In focus every column is a page as wide as the strip, and none is folded or marked off by a divider.
  const focus = zoom === 'focus';
  const comparisonSpec = review.comparison as DomainComparisonSpecDto;
  const singleDoc = isSingleDocumentReview(comparisonSpec);
  const effectiveReviewMode =
    singleDoc && reviewModeOverride !== undefined
      ? reviewModeOverride === 'unified'
        ? 'unified'
        : 'document'
      : reviewModeOverride;
  const widthMode =
    effectiveReviewMode === 'split'
      ? 'split'
      : effectiveReviewMode === 'unified' || effectiveReviewMode === 'redline' || effectiveReviewMode === 'document'
        ? 'unified'
        : singleDoc
          ? 'unified'
          : mode;
  const defaultPx = focus
    ? focusColumnPx(stripPx, defaultColumnPx(defaultWidth, widthMode, stripPx))
    : defaultColumnPx(defaultWidth, widthMode, stripPx);
  const shownFolded = useMemo(() => (focus ? new Set<string>() : folded), [focus, folded]);
  const layout = useMemo(
    () =>
      layoutColumns({
        paths,
        dividers: focus ? paths.map(() => false) : dividers,
        isCollapsed: (path) => shownFolded.has(path),
        widthOf: (path) => (focus ? defaultPx : dragged?.path === path ? dragged.px : columnWidth(widths, path, defaultPx)),
      }),
    [defaultPx, dividers, dragged, focus, paths, shownFolded, widths],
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
    // Arriving from the map, the strip opens at the file that was chosen, not at the first.
    initialOffset: () => {
      const at = paths.indexOf(useReviewViewStore.getState().focusedPath ?? '');
      return at > 0 ? (layout.offsets[at] ?? 0) : 0;
    },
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

  const discussionsError = discussions.isError ? discussions.error.message : null;
  useEffect(() => {
    if (discussionsError !== null) toast.error("Couldn't read the discussions", { message: discussionsError });
  }, [discussionsError]);

  const diffOf = useCallback((path: string) => diffs.current.get(path), []);
  const navigation = useColumnNavigation({
    scrollerRef,
    files: columns,
    offsets: layout.offsets,
    total: layout.total,
    diffOf,
  });

  // The strip opens at the current column, which the map's tile or a link from Explorer chose, without gliding there.
  const openAtCurrent = useEffectEvent(() => {
    const at = paths.indexOf(useReviewViewStore.getState().focusedPath ?? '');
    if (at > 0) navigation.goTo(at, false);
  });
  useLayoutEffect(() => {
    openAtCurrent();
  }, []);
  // Another level lays the columns out again, and the current one is put back at the edge, whichever it is: the first
  // column's start is where it was, so nothing else would move the strip to it.
  const snapToCurrent = useEffectEvent(() => navigation.goTo(navigation.currentIndex(), false));
  const level = useRef(zoom);
  useLayoutEffect(() => {
    if (level.current === zoom) return;
    level.current = zoom;
    snapToCurrent();
  }, [zoom]);

  // The question box is about the lines picked: other lines, or none, put it away.
  useEffect(() => {
    if (asking !== null && !sameSelection(selection, asking)) closeAsk();
  }, [asking, closeAsk, selection]);

  // The columns after the current one are fetched as it becomes current, so moving right never waits. The columns
  // a long jump passes are not: they mount, and fetch only if the strip stops with them on it (`load` below).
  const currentIndex = Math.max(0, paths.indexOf(focusedPath ?? ''));
  useEffect(() => {
    for (const file of columns.slice(currentIndex + 1, currentIndex + 1 + PREFETCH_AHEAD)) {
      if (!shownFolded.has(file.path) && file.status !== 'submodule') {
        void prefetch({ reviewId, snapshotId, path: file.path, options });
      }
    }
  }, [columns, currentIndex, options, prefetch, reviewId, shownFolded, snapshotId]);

  // What was kept for a round that has been replaced can never be shown again. Both are kept by round, so a strip
  // that comes back for the same round (the map took it away) finds what it left.
  useEffect(() => {
    const current = `${snapshotId}|`;
    for (const kept of [choices, memories]) {
      for (const key of kept.keys()) if (!key.startsWith(current)) kept.delete(key);
    }
  }, [choices, memories, snapshotId]);

  const actions = useColumnStripActions({
    review,
    columns,
    paths,
    byColumn,
    discussionsData,
    folded,
    shownFolded,
    layout,
    focus,
    latestRound,
    changeRequestUrl,
    onAskChat,
    keep: activeKeep,
    diffs,
    navigation,
    setDragged,
  });

  useImperativeHandle(ref, () => ({
    handle: actions.handle,
    scrollToPath: navigation.goToPath,
    revealLines: actions.revealLines,
  }), [actions.handle, actions.revealLines, navigation.goToPath]);

  const openUnchanged = opensUnchangedLines(zoom);

  return (
    <div className="review-strip" data-zoom={zoom}>
      <div
        ref={scrollerRef}
        role="region"
        aria-label="Changed files"
        className="review-strip__scroller"
        style={stripPx > 0 ? ({ '--review-strip-width': `${stripPx}px` } as CSSProperties) : undefined}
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
            const viewMode =
              effectiveReviewMode ??
              defaultViewModeFor({
                comparison: comparisonSpec,
                path,
                storedDiffMode: mode,
              });
            return (
              <ColumnStripSlot
                key={path}
                index={index}
                file={file}
                reviewId={reviewId}
                snapshotId={snapshotId}
                root={review.root}
                round={review.snapshot}
                openUnchanged={openUnchanged}
                left={layout.offsets[index] ?? 0}
                slotWidth={layout.sizes[index] ?? MIN_COLUMN_PX}
                columnWidth={layout.widths[index] ?? MIN_COLUMN_PX}
                divider={layout.dividers[index] === true}
                collapsed={shownFolded.has(path)}
                focused={path === focusedPath}
                mode={mode}
                viewMode={viewMode}
                wrap={wrap}
                options={options}
                selection={selection?.path === path ? selection : null}
                load={!navigation.scrolling}
                choiceKey={choiceKey}
                memory={memories.get(choiceKey) ?? null}
                choices={choices.get(choiceKey)}
                discussions={byColumn.get(path)}
                latestRound={latestRound}
                onAction={actions.onAction}
                onSelect={actions.onSelect}
                onMemory={actions.onMemory}
                onChoices={actions.onChoices}
                onToggleViewed={actions.onToggleViewed}
                onToggleCollapse={actions.onToggleCollapse}
                onResize={actions.onResize}
                onFocus={actions.onFocus}
                onDiffHandle={actions.onDiffHandle}
              />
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
