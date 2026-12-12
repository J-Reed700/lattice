import { useCallback, useEffect, useEffectEvent, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { useVirtualizer } from '@tanstack/react-virtual';

import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import './columns.css';
import { FileColumn, type ColumnChoices } from './FileColumn';
import { useAcceptDrafts, useDiscussions, useDismissDrafts } from '../api/discussions';
import { prefetchFileDiff, useSetViewed } from '../api/queries';
import { COMPOSER_BLOCK } from '../hooks/useColumnDiscussions';
import { useColumnNavigation } from '../hooks/useColumnNavigation';
import { useSelectionActions } from '../hooks/useSelectionActions';
import {
  columnWidth,
  defaultColumnPx,
  directoryOf,
  dividersBefore,
  layoutColumns,
  nextUnviewedIndex,
  orderColumns,
  stepIndex,
  WIDTH_STEP_PX,
} from '../model/columns';
import { discussionOrder, draftsOf, groupByPath, isOpen, neighbour } from '../model/discussions';
import { availableActions, type SelectionAction } from '../model/selectionActions';
import { focusColumnPx, opensUnchangedLines, type ZoomLevel } from '../model/zoom';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { MIN_COLUMN_PX, useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { DiffViewHandle, DiffViewMemory } from './DiffView';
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
  ref?: Ref<ColumnStripHandle>;
}

/** How many of the columns after the current one are fetched before they are moved to. */
const PREFETCH_AHEAD = 2;

/** A key press that belongs to something else: a field being typed in, or a dialog. */
const ownedElsewhere = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest('input, textarea, select, [contenteditable="true"], [role="dialog"]') !== null;

/**
 * The column strip (design §12.2): one column per changed file, side by side,
 * scrolling sideways and snapping to a column's start. Only the columns near
 * the screen are mounted, and so hold a CodeMirror each. The strip owns what
 * the keys act on (the current column, viewed, collapsed, widths); the page
 * gives it the review and the files and forwards the keys it does not read
 * itself.
 */
export function ColumnStrip({ review, files, onAskChat, zoom = 'strip', changeRequestUrl = null, ref }: ColumnStripProps) {
  const reviewId = review.id;
  const snapshotId = review.snapshot.id;
  // A file can be compared with an earlier round once there is one, whatever the heads are: a round made from the
  // files on disk kept the versions it read, and the backend says so in words when it did not keep one.
  const latestRound = review.latestSequence > 1 ? review.latestSequence : undefined;
  const queryClient = useQueryClient();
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
  const selectionActions = useSelectionActions(changeRequestUrl);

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
  const byPath = useMemo(() => groupByPath(discussions.data ?? []), [discussions.data]);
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
  // In focus every column is a page as wide as the strip, and none is folded or marked off by a divider.
  const focus = zoom === 'focus';
  const defaultPx = focus ? focusColumnPx(stripPx, defaultColumnPx(defaultWidth, mode, stripPx)) : defaultColumnPx(defaultWidth, mode, stripPx);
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

  const navigation = useColumnNavigation({
    scrollerRef,
    files: columns,
    offsets: layout.offsets,
    total: layout.total,
    diffOf: (path) => diffs.current.get(path),
  });

  // The strip opens at the current column, which the map's tile or a link from Explorer chose, without gliding there.
  const openAtCurrent = useEffectEvent(() => {
    const at = paths.indexOf(useReviewViewStore.getState().focusedPath ?? '');
    if (at > 0) navigation.goTo(at, false);
  });
  useLayoutEffect(() => {
    openAtCurrent();
  }, []);

  // The columns after the current one are fetched as it becomes current, so moving right never waits. The columns
  // a long jump passes are not: they mount, and fetch only if the strip stops with them on it (`load` below).
  const currentIndex = Math.max(0, paths.indexOf(focusedPath ?? ''));
  useEffect(() => {
    for (const file of columns.slice(currentIndex + 1, currentIndex + 1 + PREFETCH_AHEAD)) {
      if (!shownFolded.has(file.path) && file.status !== 'submodule') {
        void prefetchFileDiff(queryClient, { reviewId, snapshotId, path: file.path, options });
      }
    }
  }, [columns, currentIndex, options, queryClient, reviewId, shownFolded, snapshotId]);

  // Find opens in the current column from anywhere on the page, unless something else is being typed in.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.shiftKey) return;
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 'f' || ownedElsewhere(event.target)) return;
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

  /** The lines the keys on a selection are about: the ones picked, else the change the reader is at. */
  const actionTarget = (): LineSelection | null => {
    const { selection: picked, focusedPath: current } = useReviewViewStore.getState();
    const target = picked ?? (current === null ? null : diffs.current.get(current)?.currentChange() ?? null);
    return target && paths.includes(target.path) ? target : null;
  };

  /** `c` (and `⇧C`, which starts from the lines as a suggestion): a discussion on the lines picked, or on the change the reader is at. */
  const comment = (suggest = false): boolean => {
    const target = actionTarget();
    if (!target) {
      toast.info('Pick the lines to comment on', {
        message: 'Click line numbers to pick lines, or move to a change with j, then press c.',
      });
      return true;
    }
    if (suggest && target.side !== 'head') {
      toast.info('A suggestion goes on lines of the new version', { message: 'Pick lines on the right, or the added ones.' });
      return true;
    }
    if (target.path !== useReviewViewStore.getState().focusedPath) navigation.goToPath(target.path);
    setSelection(target);
    openComposer(target, suggest);
    // The lines may have scrolled out of their column: the composer is where the reader writes next.
    requestReveal(COMPOSER_BLOCK);
    return true;
  };

  /** An action on the picked lines, from its key or from the bar: it takes the keys' target and says why it cannot when it cannot. */
  const perform = (action: SelectionAction): boolean => {
    if (action === 'comment') return comment();
    if (action === 'suggest') return comment(true);
    const target = actionTarget();
    if (!target) {
      toast.info('Pick the lines first', { message: 'Click line numbers or select text, then use the action again.' });
      return true;
    }
    const file = columns.find((column) => column.path === target.path);
    const state = availableActions({
      side: target.side,
      status: file?.status ?? 'modified',
      root: review.root,
      round: review.snapshot,
    })[action];
    if (!state.enabled) {
      toast.info(state.reason);
      return true;
    }
    if (action === 'ask') {
      if (target.path !== useReviewViewStore.getState().focusedPath) navigation.goToPath(target.path);
      selectionActions.ask(target);
    } else if (action === 'copyLink') {
      selectionActions.copyLink(target);
    } else if (review.root !== null) {
      selectionActions.explore(review.root, target);
    }
    return true;
  };

  /** `n` and `p`: the next or previous discussion, across columns, unfolding what holds it. */
  const walk = (direction: 1 | -1): boolean => {
    const order = discussionOrder(paths, byPath, hideResolved);
    const next = neighbour(order, focusedDiscussion, direction, focusedPath, paths);
    if (!next) return false;
    const file = columns.find((column) => column.path === next.path);
    if (file && shownFolded.has(next.path)) toggleFold(file);
    const target = byPath.get(next.path)?.find((discussion) => discussion.id === next.id);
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
        // A page in focus is never folded.
        if (!focus) toggleFold(file);
        return true;
      case 'narrower':
      case 'wider': {
        // A column in focus is as wide as the strip: the keys turn the page instead.
        if (focus) {
          navigation.goTo(stepIndex(index, action === 'wider' ? 1 : -1, columns.length));
          return true;
        }
        const own = layout.widths[index];
        if (own !== undefined && !shownFolded.has(file.path)) {
          setColumnWidth(reviewId, file.path, own + (action === 'wider' ? WIDTH_STEP_PX : -WIDTH_STEP_PX));
        }
        return true;
      }
      case 'comment':
        return comment();
      case 'suggestChange':
        return perform('suggest');
      case 'askTangent':
        return perform('ask');
      case 'copyLink':
        return perform('copyLink');
      case 'exploreLines':
        return perform('explore');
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
      case 'saveFile':
        // The focused column's editor, when it has one: ⌘S saves it from anywhere in the column, not only from inside the editor.
        return diffs.current.get(useReviewViewStore.getState().focusedPath ?? file.path)?.save() ?? false;
      default:
        return navigation.navigate(action);
    }
  };

  /** Lines asked to be shown before their column had a diff view to show them in: shown when it appears. */
  const pendingReveal = useRef<{ path: string; side: 'base' | 'head'; line: number } | null>(null);
  const revealLines: ColumnStripHandle['revealLines'] = (path, side, startLine, lineCount) => {
    if (!paths.includes(path)) return;
    setSelection({ path, side, startLine, lineCount });
    navigation.goToPath(path, false);
    const diff = diffs.current.get(path);
    if (diff) diff.revealLines(side, startLine);
    else pendingReveal.current = { path, side, line: startLine };
  };
  useImperativeHandle(ref, () => ({ handle, scrollToPath: navigation.goToPath, revealLines }));

  return (
    <div className="review-strip" data-zoom={zoom}>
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
              <div key={path} className="review-slot" data-flip={path} style={{ left: layout.offsets[index], width: layout.sizes[index] }}>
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
                  round={review.snapshot}
                  openUnchanged={opensUnchangedLines(zoom)}
                  onAction={perform}
                  width={layout.widths[index] ?? MIN_COLUMN_PX}
                  collapsed={shownFolded.has(path)}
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
                  discussions={byPath.get(path)}
                  latestRound={latestRound}
                  onSelect={setSelection}
                  onToggleViewed={() => toggleViewed(file, index)}
                  onToggleCollapse={() => toggleFold(file)}
                  onResize={(px, commit) => resize(path, px, commit)}
                  onFocus={() => setFocusedPath(path)}
                  diffRef={(diff) => {
                    if (!diff) {
                      diffs.current.delete(path);
                      return;
                    }
                    diffs.current.set(path, diff);
                    const waiting = pendingReveal.current;
                    if (waiting?.path === path) {
                      pendingReveal.current = null;
                      diff.revealLines(waiting.side, waiting.line);
                    }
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
