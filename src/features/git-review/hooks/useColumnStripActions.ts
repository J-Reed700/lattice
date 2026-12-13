import { useCallback, useEffect, useLayoutEffect, useRef, type Dispatch, type RefObject, type SetStateAction } from 'react';

import { isMacOS } from '@/config/shortcuts';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { COMPOSER_BLOCK } from './useColumnDiscussions';
import { readsItsOwnKeys } from './useReviewKeys';
import { useSelectionActions } from './useSelectionActions';
import { useAcceptDrafts, useDismissDrafts } from '../api/discussions';
import { useSetViewed } from '../api/queries';
import { isComparing, nextUnviewedIndex, stepIndex, WIDTH_STEP_PX, type ColumnLayout } from '../model/columns';
import { discussionOrder, draftsOf, holdsSide, isOpen, neighbour, NOT_THIS_FILES_LINES } from '../model/discussions';
import { availableActions, type SelectionAction } from '../model/selectionActions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { ColumnNavigation } from './useColumnNavigation';
import type { ColumnKeep } from '../components/columnKeep';
import type { AskChatFocus, ColumnStripHandle } from '../components/ColumnStrip';
import type { DiffViewHandle, DiffViewMemory } from '../components/DiffView';
import type { ColumnChoices } from '../components/FileColumn';
import type { ReviewAction } from '../model/keymap';

export interface UseColumnStripActionsArgs {
  review: Wire.GitReviewDto;
  columns: readonly Wire.FileChangeDto[];
  paths: readonly string[];
  byColumn: ReadonlyMap<string, Wire.DiscussionDto[]>;
  discussionsData: readonly Wire.DiscussionDto[];
  folded: ReadonlySet<string>;
  shownFolded: ReadonlySet<string>;
  layout: ColumnLayout;
  focus: boolean;
  latestRound: number | undefined;
  changeRequestUrl: string | null;
  onAskChat?: (focus: AskChatFocus) => void;
  keep: ColumnKeep;
  diffs: RefObject<Map<string, DiffViewHandle>>;
  navigation: ColumnNavigation;
  setDragged: Dispatch<SetStateAction<{ path: string; px: number } | null>>;
}

/**
 * Owns strip-level commands, keyboard shortcuts (⌘F and `ColumnStripHandle`),
 * and stable callbacks bound into each memoized `ColumnStripSlot`.
 */
export function useColumnStripActions({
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
  keep,
  diffs,
  navigation,
  setDragged,
}: UseColumnStripActionsArgs) {
  const reviewId = review.id;
  const snapshotId = review.snapshot.id;
  const { memories, choices } = keep;

  const { mutate: setViewedMutate } = useSetViewed();
  const { mutate: acceptDraftsMutate } = useAcceptDrafts();
  const { mutate: dismissDraftsMutate } = useDismissDrafts();
  const selectionActions = useSelectionActions(changeRequestUrl);

  const openComposer = useDiscussionViewStore((state) => state.openComposer);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setBand = useDiscussionViewStore((state) => state.setBand);
  const setFocusedDiscussion = useDiscussionViewStore((state) => state.setFocusedDiscussion);
  const requestReveal = useDiscussionViewStore((state) => state.requestReveal);

  const setColumnWidth = useReviewViewStore((state) => state.setColumnWidth);
  const toggleCollapsed = useReviewViewStore((state) => state.toggleCollapsed);
  const reopen = useReviewViewStore((state) => state.setReopened);
  const setFocusedPath = useReviewViewStore((state) => state.setFocusedPath);
  const setSelection = useReviewViewStore((state) => state.setSelection);

  /** Lines asked to be shown before their column had a diff view to show them in: shown when it appears. */
  const pendingReveal = useRef<{ path: string; side: 'base' | 'head'; line: number } | null>(null);

  const latestRef = useRef({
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
    onAskChat,
    selectionActions,
    navigation,
  });
  useLayoutEffect(() => {
    latestRef.current = {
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
      onAskChat,
      selectionActions,
      navigation,
    };
  });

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
  }, [diffs]);

  /** Folds or unfolds a column. A viewed one that folded itself is unfolded by remembering it, not by a flag. */
  const onToggleCollapse = useCallback(
    (file: Wire.FileChangeDto) => {
      const { collapsed, autoCollapseViewed } = useReviewViewStore.getState();
      const flagged = collapsed[file.path] === true;
      if (latestRef.current.folded.has(file.path)) {
        if (flagged) toggleCollapsed(file.path);
        if (autoCollapseViewed && file.viewed === 'yes') reopen(file.path, true);
      } else {
        reopen(file.path, false);
        if (!flagged) toggleCollapsed(file.path);
      }
    },
    [reopen, toggleCollapsed],
  );

  /** Marks the file viewed, or clears it; a file just viewed moves the reader on to the next one not yet viewed. */
  const onToggleViewed = useCallback(
    (file: Wire.FileChangeDto, index: number) => {
      const viewed = file.viewed !== 'yes';
      setViewedMutate({ reviewId, snapshotId, path: file.path, viewed });
      reopen(file.path, false);
      if (!viewed) return;
      const next = nextUnviewedIndex(latestRef.current.columns, index);
      if (next !== null) latestRef.current.navigation.goTo(next);
    },
    [reopen, reviewId, setViewedMutate, snapshotId],
  );

  const onResize = useCallback(
    (path: string, px: number, commit: boolean) => {
      if (commit) {
        setDragged(null);
        setColumnWidth(reviewId, path, px);
      } else {
        setDragged({ path, px });
      }
    },
    [reviewId, setColumnWidth, setDragged],
  );

  const onMemory = useCallback((choiceKey: string, memory: DiffViewMemory) => {
    memories.set(choiceKey, memory);
  }, [memories]);

  const onChoices = useCallback((choiceKey: string, next: ColumnChoices) => {
    choices.set(choiceKey, next);
  }, [choices]);

  const onDiffHandle = useCallback(
    (path: string, diff: DiffViewHandle | null) => {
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
    },
    [diffs],
  );

  /** Whether the column shows its file since an earlier round, whose lines no discussion is on. */
  const comparing = useCallback(
    (path: string): boolean => isComparing(choices.get(`${snapshotId}|${path}`)?.since ?? null, latestRef.current.latestRound),
    [choices, snapshotId],
  );

  /** Refuses lines of a column that shows its file since an earlier round: they are not the round's, so nothing is anchored on them. */
  const refusedWhileComparing = useCallback(
    (path: string, what: string): boolean => {
      if (!comparing(path)) return false;
      toast.info(`Go back to this round to ${what}`, {
        message: 'This column shows the file since an earlier round, and those lines are not the round’s.',
      });
      return true;
    },
    [comparing],
  );

  /** The lines the keys on a selection are about: the ones picked, else the change the reader is at. */
  const actionTarget = useCallback((): LineSelection | null => {
    const { selection: picked, focusedPath: current } = useReviewViewStore.getState();
    const target = picked ?? (current === null ? null : diffs.current.get(current)?.currentChange() ?? null);
    return target && latestRef.current.paths.includes(target.path) ? target : null;
  }, [diffs]);

  /** `c` (and `⇧C`, which starts from the lines as a suggestion): a discussion on the lines picked, or on the change the reader is at. */
  const comment = useCallback(
    (suggest = false): boolean => {
      const target = actionTarget();
      if (!target) {
        toast.info('Pick the lines to comment on', {
          message: 'Click line numbers to pick lines, or move to a change with j, then press c.',
        });
        return true;
      }
      if (refusedWhileComparing(target.path, 'comment')) return true;
      if (suggest && target.side !== 'head') {
        toast.info('A suggestion goes on lines of the new version', { message: 'Pick lines on the right, or the added ones.' });
        return true;
      }
      const file = latestRef.current.columns.find((column) => column.path === target.path);
      if (file && !holdsSide(file.status, target.side)) {
        toast.info(NOT_THIS_FILES_LINES.title, { message: NOT_THIS_FILES_LINES.message });
        return true;
      }
      if (target.path !== useReviewViewStore.getState().focusedPath) latestRef.current.navigation.goToPath(target.path);
      setSelection(target);
      openComposer(target, suggest);
      // The lines may have scrolled out of their column: the composer is where the reader writes next.
      requestReveal(COMPOSER_BLOCK);
      return true;
    },
    [actionTarget, openComposer, refusedWhileComparing, requestReveal, setSelection],
  );

  /** An action on the picked lines, from its key or from the bar: it takes the keys' target and says why it cannot when it cannot. */
  const onAction = useCallback(
    (action: SelectionAction): boolean => {
      if (action === 'comment') return comment();
      if (action === 'suggest') return comment(true);
      const target = actionTarget();
      if (!target) {
        toast.info('Pick the lines first', { message: 'Click line numbers or select text, then use the action again.' });
        return true;
      }
      if (refusedWhileComparing(target.path, 'use these lines')) return true;
      const { columns: cols, review: currentReview, navigation: nav, selectionActions: actions } = latestRef.current;
      const file = cols.find((column) => column.path === target.path);
      const state = availableActions({
        side: target.side,
        status: file?.status ?? 'modified',
        root: currentReview.root,
        round: currentReview.snapshot,
      })[action];
      if (!state.enabled) {
        toast.info(state.reason);
        return true;
      }
      if (action === 'ask') {
        if (target.path !== useReviewViewStore.getState().focusedPath) nav.goToPath(target.path);
        actions.ask(target);
      } else if (action === 'copyLink') {
        actions.copyLink(target, file?.oldPath ?? null);
      } else if (currentReview.root !== null) {
        actions.explore(currentReview.root, target);
      }
      return true;
    },
    [actionTarget, comment, refusedWhileComparing],
  );

  /** `n` and `p`: the next or previous discussion, across columns, unfolding what holds it. */
  const walk = useCallback(
    (direction: 1 | -1): boolean => {
      const { paths: curPaths, columns: curCols, byColumn: curByColumn, shownFolded: curFolded, navigation: nav } = latestRef.current;
      const { hideResolved, focusedDiscussion, folds } = useDiscussionViewStore.getState();
      const focusedPath = useReviewViewStore.getState().focusedPath;
      // A column that shows another round's changes draws none of its discussions, so there is nothing there to walk to.
      const order = discussionOrder(
        curPaths.filter((path) => !comparing(path)),
        curByColumn,
        hideResolved,
      );
      const next = neighbour(order, focusedDiscussion, direction, focusedPath, curPaths);
      if (!next) return false;
      const file = curCols.find((column) => column.path === next.path);
      if (file && curFolded.has(next.path)) onToggleCollapse(file);
      const target = curByColumn.get(next.path)?.find((discussion) => discussion.id === next.id);
      if (target && !isOpen(folds, target)) setFold(next.id, true);
      if (next.outdated) setBand(next.path, true);
      setFocusedDiscussion(next.id);
      nav.goToPath(next.path);
      requestReveal(next.id);
      return true;
    },
    [comparing, onToggleCollapse, requestReveal, setBand, setFocusedDiscussion, setFold],
  );

  /** `a` and `d`: the drafts in the discussion the reader is at; there is nothing to do where it has none. */
  const settleDrafts = useCallback(
    (settle: (args: { reviewId: string; commentIds: string[] }) => void): boolean => {
      const focusedDiscussion = useDiscussionViewStore.getState().focusedDiscussion;
      const target = latestRef.current.discussionsData.find((discussion) => discussion.id === focusedDiscussion);
      const commentIds = target ? draftsOf(target).map((draft) => draft.id) : [];
      if (commentIds.length === 0) return false;
      settle({ reviewId, commentIds });
      return true;
    },
    [reviewId],
  );

  /** ⌘↵: the chat is asked about the lines picked, or else the file the reader is in. */
  const ask = useCallback((): boolean => {
    const askChat = latestRef.current.onAskChat;
    if (!askChat) return false;
    const { selection: picked, focusedPath: current } = useReviewViewStore.getState();
    if (picked) {
      askChat({ path: picked.path, side: picked.side, selection: { start: picked.startLine, count: picked.lineCount } });
      return true;
    }
    if (current === null) return false;
    askChat({ path: current, side: 'head', selection: null });
    return true;
  }, []);

  const handle = useCallback(
    (action: ReviewAction): boolean => {
      const { columns: curCols, focus: curFocus, layout: curLayout, shownFolded: curFolded, navigation: nav } = latestRef.current;
      const index = nav.currentIndex();
      const file = curCols[index];
      if (!file) return false;
      switch (action) {
        case 'toggleViewed':
          onToggleViewed(file, index);
          return true;
        case 'toggleCollapse':
          // A page in focus is never folded.
          if (!curFocus) onToggleCollapse(file);
          return true;
        case 'narrower':
        case 'wider': {
          // A column in focus is as wide as the strip: the keys turn the page instead.
          if (curFocus) {
            nav.goTo(stepIndex(index, action === 'wider' ? 1 : -1, curCols.length));
            return true;
          }
          const own = curLayout.widths[index];
          if (own !== undefined && !curFolded.has(file.path)) {
            setColumnWidth(reviewId, file.path, own + (action === 'wider' ? WIDTH_STEP_PX : -WIDTH_STEP_PX));
          }
          return true;
        }
        case 'comment':
          return comment();
        case 'suggestChange':
          return onAction('suggest');
        case 'askTangent':
          return onAction('ask');
        case 'copyLink':
          return onAction('copyLink');
        case 'exploreLines':
          return onAction('explore');
        case 'nextDiscussion':
          return walk(1);
        case 'prevDiscussion':
          return walk(-1);
        case 'acceptDraft':
          return settleDrafts(acceptDraftsMutate);
        case 'dismissDraft':
          return settleDrafts(dismissDraftsMutate);
        case 'askChat':
          return ask();
        case 'saveFile':
          // The focused column's editor, when it has one: ⌘S saves it from anywhere in the column, not only from inside the editor.
          return diffs.current.get(useReviewViewStore.getState().focusedPath ?? file.path)?.save() ?? false;
        default:
          return nav.navigate(action);
      }
    },
    [
      acceptDraftsMutate,
      ask,
      comment,
      diffs,
      dismissDraftsMutate,
      onAction,
      onToggleCollapse,
      onToggleViewed,
      reviewId,
      setColumnWidth,
      settleDrafts,
      walk,
    ],
  );

  const revealLines = useCallback<ColumnStripHandle['revealLines']>(
    (path, side, startLine, lineCount) => {
      if (!latestRef.current.paths.includes(path)) return;
      setSelection({ path, side, startLine, lineCount });
      latestRef.current.navigation.goToPath(path, false);
      const diff = diffs.current.get(path);
      if (diff) diff.revealLines(side, startLine);
      else pendingReveal.current = { path, side, line: startLine };
    },
    [diffs, setSelection],
  );

  return {
    onAction,
    onSelect: setSelection,
    onFocus: setFocusedPath,
    onMemory,
    onChoices,
    onToggleViewed,
    onToggleCollapse,
    onResize,
    onDiffHandle,
    handle,
    revealLines,
  };
}
