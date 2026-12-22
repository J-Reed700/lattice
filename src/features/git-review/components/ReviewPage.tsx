import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useSearchParams } from 'react-router';

import { SectionLoading } from '@/components/LoadingState';
import { SplitHandle } from '@/components/ui/SplitHandle';
import { useRequestedTangentHost } from '@/features/chat';
import { useCodeTangentSurface } from '@/features/code-tangents';
import { useExplorerIndexCommands } from '@/features/explorer';
import { registerEditorFlush } from '@/features/file-edit';
import { READER_FOCUSED_CHAT_WIDTH, ReaderPane } from '@/features/reading/components/ReaderPane';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import {
  READER_MAX_WIDTH,
  READER_MIN_CHAT_WIDTH,
  READER_MIN_WIDTH,
  useReaderStore,
} from '@/features/reading/stores/readerStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { createColumnKeep } from './columnKeep';
import { ColumnStrip, type ColumnStripHandle } from './ColumnStrip';
import { FileRail } from './FileRail';
import { FlipIn } from './FlipIn';
import { ForgeHostsDialog } from './forge/ForgeHostsDialog';
import { ForgeReviewProvider, useLinkedReview } from './forge/ForgeReviewContext';
import { OverviewColumn } from './forge/OverviewColumn';
import { SubmitReviewHost } from './forge/SubmitReviewHost';
import { MapGrid } from './MapGrid';
import { ReferenceColumn } from './ReferenceColumn';
import { ReviewChat } from './ReviewChat';
import { ReviewFooter } from './ReviewFooter';
import { ReviewLeaveGuard } from './ReviewLeaveGuard';
import { ReviewStart } from './ReviewStart';
import { ReviewToolbar } from './ReviewToolbar';
import { ReviewUnavailable } from './ReviewUnavailable';
import { StaleBanner } from './StaleBanner';
import { useReviewEvents } from '../api/events';
import { useRefreshReview, useReview, useReviewFiles, useStatsRefresh } from '../api/queries';
import { reviewLensOf, reviewSourceKindOf, type DomainComparisonSpecDto, type ReviewSourceKindDto } from '../api/reviewTypes';
import { useEditMode } from '../hooks/useEditMode';
import { useElementWidth } from '../hooks/useElementWidth';
import { useOpenAtFile } from '../hooks/useOpenAtFile';
import { usePasteChangeRequest } from '../hooks/usePasteChangeRequest';
import { usePinchZoom } from '../hooks/usePinchZoom';
import { useRepositoryFilter } from '../hooks/useRepositoryFilter';
import { useReviewChat } from '../hooks/useReviewChat';
import { ReviewChatActionsContext } from '../hooks/useReviewChatActions';
import { useReviewKeys } from '../hooks/useReviewKeys';
import { useReviewPaletteCommands } from '../hooks/useReviewPaletteCommands';
import { useReviewShortcutSheet } from '../hooks/useReviewShortcutSheet';
import { useReviewThread } from '../hooks/useReviewThread';
import { useReviewThreadHost } from '../hooks/useReviewThreadHost';
import { useZoomFlip } from '../hooks/useZoomFlip';
import { describeNoChanges } from '../model/comparison';
import { defaultViewModeFor, isGitSource, isSingleDocumentReview } from '../model/contentKind';
import { EMPTY_FILTER, type Filter } from '../model/filter';
import { REVIEW_START_PATH } from '../model/paths';
import { stepZoom, type ZoomLevel } from '../model/zoom';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { flushColumnEdits, useEditViewStore } from '../stores/editViewStore';
import { useForgePublishStore } from '../stores/forgePublishStore';
import { useForgeViewStore } from '../stores/forgeViewStore';
import { DEFAULT_CHAT_PX, MAX_CHAT_PX, MIN_CHAT_PX, useReviewViewStore } from '../stores/reviewViewStore';

import type { FilterEditRequest } from './FilterBar';
import type { ReviewActionHandlers } from '../model/keymap';
import type { ReferenceRequest } from '../model/reference';

import './review.css';
import './zoom.css';

/** With no file list beside them, the columns keep at least this much of the row, whatever the chat is dragged to. */
const STRIP_MIN_PX = 480;
/** The file list's own width, as `FileRail` draws it. */
const FILE_RAIL_PX = 232;
/** With the file list and the chat both open, a strip narrower than this shows no readable line of a diff. */
const STRIP_READABLE_PX = 280;

/** A sentence in the middle of the page, for a list that shows nothing. */
function Notice({ children, action }: { children: ReactNode; action?: { label: string; onClick: () => void } }) {
  return (
    <div className="flex h-full items-center justify-center px-6">
      <p className="text-center text-sm text-text-muted">
        {children}
        {action && (
          <>
            {' · '}
            <button
              type="button"
              onClick={action.onClick}
              className="rounded-sm text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              {action.label}
            </button>
          </>
        )}
      </p>
    </div>
  );
}

/** One open review: its toolbar, its file list and the column strip. Remounts, and so starts afresh, for another review. */
function ReviewWorkspace({ reviewId }: { reviewId: string }) {
  const navigate = useAppNavigate();
  const stripRef = useRef<ColumnStripHandle>(null);
  /** The linked change request's column, and the columns' own place: `o` goes to one and back to the other. */
  const overviewRef = useRef<HTMLElement>(null);
  /** The strip's own place, for `o` to return to and for the pinch to be heard on. */
  const [bodyEl, setBodyEl] = useState<HTMLDivElement | null>(null);
  const review = useReview(reviewId);
  const refresh = useRefreshReview();
  const reviewComparison = review.data ? (review.data.comparison as DomainComparisonSpecDto) : undefined;
  const reviewSourceKind =
    review.data && reviewComparison
      ? reviewSourceKindOf({
          sourceKind: (review.data as { sourceKind?: ReviewSourceKindDto }).sourceKind,
          comparison: reviewComparison,
        })
      : undefined;
  const reviewLens = review.data ? reviewLensOf(review.data as { lens?: ReturnType<typeof reviewLensOf> }) : undefined;
  // Repository settings & presets apply to Git repositories only; non-git folders skip them and start with EMPTY_FILTER.
  const repoSettingsRoot =
    review.data === undefined ? undefined : reviewSourceKind && isGitSource(reviewSourceKind) ? review.data.root : null;
  const { starting, remember } = useRepositoryFilter(repoSettingsRoot);
  /** What a person set the filter to. It lives here, not in the URL, and starts afresh for each review. */
  const [edited, setEdited] = useState<Filter | null>(null);
  const filter = edited ?? starting;
  const [filterRequest, setFilterRequest] = useState<FilterEditRequest | null>(null);
  const clearFilterRequest = useCallback(() => setFilterRequest(null), []);
  const snapshotId = review.data?.snapshot.id ?? null;
  const files = useReviewFiles(reviewId, filter ? snapshotId : null, filter ?? EMPTY_FILTER);
  // While a new round's files are read, the last round's list is still held; its columns are not this round's.
  const list = files.data?.snapshotId === snapshotId ? files.data : undefined;
  const shown = useMemo(() => list?.files ?? [], [list]);
  const shownPaths = useMemo(() => new Set(shown.map((file) => file.path)), [shown]);
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const setFocusedPath = useReviewViewStore((state) => state.setFocusedPath);
  const fileRailOpen = useReviewViewStore((state) => state.fileRailOpen);
  const toggleFileRail = useReviewViewStore((state) => state.toggleFileRail);
  const resetSession = useReviewViewStore((state) => state.resetSession);
  const setSelection = useReviewViewStore((state) => state.setSelection);
  const cycleToolbar = useReviewViewStore((state) => state.cycleToolbar);
  const toggleDiffMode = useReviewViewStore((state) => state.toggleDiffMode);
  const toggleWrap = useReviewViewStore((state) => state.toggleWrap);
  const zoom = useReviewViewStore((state) => state.zoom);
  const codePx = useReviewViewStore((state) => state.codePx);
  const stepCode = useReviewViewStore((state) => state.stepCode);
  const chatOpen = useReviewViewStore((state) => state.chatOpen);
  const setChatOpen = useReviewViewStore((state) => state.setChatOpen);
  const chatSide = useReviewViewStore((state) => state.chatSide);
  const chatWidth = useReviewViewStore((state) => state.chatWidth);
  const setChatWidth = useReviewViewStore((state) => state.setChatWidth);
  const toggleChat = useReviewViewStore((state) => state.toggleChat);
  const swapChatSide = useReviewViewStore((state) => state.swapChatSide);
  const [chatExpanded, setChatExpanded] = useState(false);
  const wideChat = chatOpen && chatExpanded;
  const wideChatRef = useRef(wideChat);
  wideChatRef.current = wideChat;
  const toggleChatExpanded = useCallback(() => setChatExpanded((value) => !value), []);
  useEffect(() => {
    if (!chatOpen) setChatExpanded(false);
  }, [chatOpen]);
  const { mutate: refreshReview, mutateAsync: readRoundAgain, isPending: refreshing } = refresh;
  const editSaved = useEditViewStore((state) => state.saved.length > 0);
  useStatsRefresh(reviewId, snapshotId, review.data?.statsComplete);
  // The repository moving on, and discussions the chat writes, arrive as events while the review is open.
  useReviewEvents(reviewId);

  // The review's chat, and the page's side of it: what it is told, where its references open.
  const root = review.data?.root ?? null;
  const threads = useReviewThread({
    reviewId,
    root,
    title: review.data?.title ?? null,
    // A collapsed chat starts no thread; asking it something opens it first.
    autoCreate: chatOpen && review.data !== undefined,
  });
  const { actions: chatActions, focusRequest } = useReviewChat({ review: review.data, filter: filter ?? EMPTY_FILTER, threads });
  // A tangent asked under the lines hangs from this chat's thread, and "Open in panel" needs the chat on screen to open it in.
  useCodeTangentSurface(root === null ? null : { root, reviewId, threadId: threads.ensureActive });
  const openChatForTangent = useCallback(() => setChatOpen(true), [setChatOpen]);
  useRequestedTangentHost({ threads, onOpenChat: openChatForTangent });
  const changeRequestUrl = useLinkedReview()?.changeRequest?.webUrl ?? null;
  /** A chat reference to a version the strip has no column for, shown read-only beside it. */
  const [reference, setReference] = useState<ReferenceRequest | null>(null);
  // How close the reader is (design §12.12): a change of level is carried by the file the reader had, so it is never a jump.
  const { capture } = useZoomFlip(zoom);
  const zoomTo = useCallback(
    (next: ZoomLevel, path: string | null = null) => {
      const view = useReviewViewStore.getState();
      if (next === view.zoom) return;
      const target = path ?? view.focusedPath;
      capture(target);
      if (target !== null) view.setFocusedPath(target);
      view.setZoom(next);
    },
    [capture],
  );
  const zoomBy = useCallback(
    (direction: 1 | -1, path: string | null = null) => zoomTo(stepZoom(useReviewViewStore.getState().zoom, direction), path),
    [zoomTo],
  );
  usePinchZoom(bodyEl, zoomBy);
  /** Lines a chat reference asked to be shown while the map or wide chat hid the strip: shown once the strip is visible again. */
  const waitingReveal = useRef<Parameters<ColumnStripHandle['revealLines']> | null>(null);
  const waitingScroll = useRef<string | null>(null);
  /** What a chat reference asks of the strip: restores wide chat and brings the strip back from the map if needed. */
  const revealing = useRef({
    scrollToPath: (path: string) => {
      if (wideChatRef.current) {
        waitingScroll.current = path;
        setChatExpanded(false);
        if (!stripRef.current) zoomTo('strip', path);
        return;
      }
      if (stripRef.current) stripRef.current.scrollToPath(path);
      else zoomTo('strip', path);
    },
    revealLines: (path: string, side: 'base' | 'head', startLine: number, lineCount: number) => {
      if (wideChatRef.current) {
        waitingReveal.current = [path, side, startLine, lineCount];
        setChatExpanded(false);
        if (!stripRef.current) zoomTo('strip', path);
        return;
      }
      if (stripRef.current) {
        stripRef.current.revealLines(path, side, startLine, lineCount);
        return;
      }
      waitingReveal.current = [path, side, startLine, lineCount];
      zoomTo('strip', path);
    },
  });
  useLayoutEffect(() => {
    if (wideChat || stripRef.current === null) return;
    const waiting = waitingReveal.current;
    if (waiting !== null) {
      waitingReveal.current = null;
      waitingScroll.current = null;
      stripRef.current.revealLines(...waiting);
      return;
    }
    const scrollPath = waitingScroll.current;
    if (scrollPath !== null) {
      waitingScroll.current = null;
      stripRef.current.scrollToPath(scrollPath);
    }
  });
  /** The strip's memory of its columns, which the map takes the strip away from and gives back. */
  const [columnKeep] = useState(createColumnKeep);
  const referenceCount = useRef(0);
  const openReference = useCallback((request: Omit<ReferenceRequest, 'nonce'>) => {
    setChatExpanded(false);
    referenceCount.current += 1;
    setReference({ ...request, nonce: referenceCount.current });
  }, []);
  useReviewThreadHost({
    reviewId,
    root,
    snapshotId,
    headKind: review.data?.snapshot.headKind ?? null,
    filter: filter ?? null,
    shownPaths,
    strip: revealing,
    onReference: openReference,
  });
  const [row, setRow] = useState<HTMLDivElement | null>(null);
  const rowWidth = useElementWidth(row);
  // A small window has room for the diff and one column beside it. The chat, the later one opened, holds the file list
  // back; asking for the list closes the chat. The reader's own choice is kept, so a wider window shows both again.
  const crowded = Boolean(rowWidth) && chatOpen && rowWidth < FILE_RAIL_PX + MIN_CHAT_PX + STRIP_READABLE_PX;
  const fileListShown = fileRailOpen && !crowded;
  // An expanded chat covers the columns, and the list with them.
  const fileListInView = fileListShown && !wideChat;
  const toggleFileList = useCallback(() => {
    if (fileListInView) {
      toggleFileRail();
      return;
    }
    setChatExpanded(false);
    if (crowded) setChatOpen(false);
    if (!fileRailOpen) toggleFileRail();
  }, [crowded, fileListInView, fileRailOpen, setChatOpen, toggleFileRail]);
  const [readerFocused, setReaderFocused] = useState(false);
  const readerSession = useReaderStore((state) => state.session);
  const readerWidth = useReaderStore((state) => state.width);
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const readerOpen = Boolean(
    readerSession?.citations[readerSession.index] &&
      (!readerSession.citing || showCitations),
  );

  // Opening a review opens its repository's folder index, so the chat can search the code by meaning.
  const index = useExplorerIndexCommands();
  useEffect(() => {
    if (!root) return;
    let current = true;
    void index.open(root, () => current);
    return () => {
      current = false;
    };
  }, [index, root]);

  // A read that fails behind data already shown leaves the page as it is, and says so.
  const reviewRefetchError = review.isRefetchError ? review.error : null;
  const filesRefetchError = files.isRefetchError ? files.error : null;
  useEffect(() => {
    if (reviewRefetchError) {
      toast.error("Couldn't check the review for changes", { message: reviewRefetchError.message });
    }
  }, [reviewRefetchError]);
  useEffect(() => {
    if (filesRefetchError) toast.error("Couldn't update the list of changes", { message: filesRefetchError.message });
  }, [filesRefetchError]);

  // Collapsed columns, the focus and the selection belong to the review just left, and so do the discussions
  // that were folded or being written: they outlive the strip, which the map takes away and brings back.
  useEffect(() => {
    resetSession();
    return resetSession;
  }, [resetSession, reviewId]);
  const resetDiscussions = useDiscussionViewStore((state) => state.resetSession);
  useEffect(() => {
    resetDiscussions();
    return resetDiscussions;
  }, [resetDiscussions, reviewId]);
  // A selection is lines of one round.
  useEffect(() => setSelection(null), [setSelection, snapshotId]);

  // A new round has what Edit saved in it: the banner stops promising that it will.
  const refreshNow = useCallback(
    () =>
      refreshReview(
        { reviewId },
        {
          onSuccess: () => useEditViewStore.getState().clearSaved(),
          onError: (error) => toast.error("Couldn't refresh the review", { message: error.message }),
        },
      ),
    [refreshReview, reviewId],
  );
  /** The same, for what must wait for the new round (Edit starting, or ending after a save). */
  const refreshAndWait = useCallback(
    () => readRoundAgain({ reviewId }).then(() => useEditViewStore.getState().clearSaved()),
    [readRoundAgain, reviewId],
  );
  const { refetch: readReviewAgain } = review;
  const recheck = useCallback(() => readReviewAgain().then((read) => read.data), [readReviewAgain]);
  // Edit mode (design §12.13): the toggle, the keys and the palette turn it on and off, and it reads the round again on the way.
  const edit = useEditMode({ review: review.data, refresh: refreshAndWait, recheck });
  useEffect(() => {
    if (edit.editing) setChatExpanded(false);
  }, [edit.editing]);

  const stale = review.data?.staleness.stale === true;
  const linked = (review.data?.changeRequest ?? null) !== null;
  const clearActiveFilter = useCallback(() => setEdited(EMPTY_FILTER), []);
  // Arriving from Explorer's switch: the file it was showing, at the line it was at.
  useOpenAtFile({
    // A round with no files is ready too: the file asked for is then said to have no changes, not waited for forever.
    ready: list !== undefined,
    readsDisk: review.data !== undefined && review.data.snapshot.headKind !== 'commit',
    stale,
    refreshing,
    refresh: refreshNow,
    files: shown,
    hiddenCount: list ? Math.max(0, list.total - shown.length) : 0,
    onClearFilter: clearActiveFilter,
    strip: stripRef,
  });
  const toggleOverview = useCallback(() => {
    setChatExpanded(false);
    if (overviewRef.current?.contains(document.activeElement)) {
      bodyEl?.focus();
      return;
    }
    const { overview, setOverview } = useForgeViewStore.getState();
    if (overview !== 'pinned') setOverview('pinned');
    // A column that was hidden or folded mounts on the render this press causes.
    setTimeout(() => document.querySelector<HTMLElement>('[data-review-overview]')?.focus(), 0);
  }, [bodyEl]);
  const handlers = useMemo<ReviewActionHandlers>(
    () => ({
      // Keys for a linked change request: a review of local changes has neither an Overview nor a review to submit.
      ...(linked ? { overview: toggleOverview, submitReview: () => useForgePublishStore.getState().setSubmitOpen(true) } : {}),
      cycleToolbar,
      toggleDiffMode: () => {
        const state = useReviewViewStore.getState();
        if (reviewComparison && isSingleDocumentReview(reviewComparison)) {
          const active = state.reviewModes[reviewId] === 'unified' ? 'unified' : 'document';
          state.setReviewMode(reviewId, active === 'unified' ? 'document' : 'unified');
          return;
        }
        const activePath = state.focusedPath ?? shown[0]?.path ?? null;
        const currentMode =
          state.reviewModes[reviewId] ??
          (reviewComparison && activePath
            ? defaultViewModeFor({ comparison: reviewComparison, path: activePath, storedDiffMode: state.diffMode })
            : state.diffMode);
        toggleDiffMode(reviewId, currentMode);
      },
      toggleWrap,
      toggleEdit: edit.toggle,
      filterPath: () => {
        // The path filter lives on the toolbar's second row.
        useReviewViewStore.setState({ toolbar: 'full' });
        setFilterRequest({ kind: 'pathText' });
      },
      // The key refreshes when the review says it is stale (design §12.8); the toolbar's button can be pressed any time.
      refresh: () => {
        if (stale && !refreshing) refreshNow();
      },
      toggleChat,
      swapChatSide,
      // Handling the change (design §12.12): how close the reader is, and how large the code is.
      zoomIn: () => zoomBy(1),
      zoomOut: () => zoomBy(-1),
      zoomReset: () => zoomTo('strip'),
      toggleMap: () => zoomTo(useReviewViewStore.getState().zoom === 'map' ? 'strip' : 'map'),
      textLarger: () => stepCode(1),
      textSmaller: () => stepCode(-1),
      textReset: () => stepCode(0),
    }),
    [
      cycleToolbar,
      edit.toggle,
      linked,
      refreshNow,
      refreshing,
      reviewComparison,
      reviewId,
      shown,
      stale,
      stepCode,
      swapChatSide,
      toggleChat,
      toggleDiffMode,
      toggleOverview,
      toggleWrap,
      zoomBy,
      zoomTo,
    ],
  );
  const applyPreset = useCallback(
    (preset: Wire.PresetDto) => {
      setEdited(preset.filter);
      remember(preset);
    },
    [remember],
  );
  const leaveReview = useCallback(() => navigate(REVIEW_START_PATH), [navigate]);
  const openFromMap = useCallback((path: string) => zoomTo('strip', path), [zoomTo]);
  const selectRailFile = useCallback(
    (path: string) => (stripRef.current ? stripRef.current.scrollToPath(path) : zoomTo('strip', path)),
    [zoomTo],
  );
  const scrubRailFile = useCallback(
    (path: string) => (stripRef.current ? stripRef.current.scrollToPath(path, false) : setFocusedPath(path)),
    [setFocusedPath],
  );
  const closeReference = useCallback(() => setReference(null), []);
  const resetChatWidth = useCallback(() => setChatWidth(DEFAULT_CHAT_PX), [setChatWidth]);
  const { reviewWithAi: runReviewWithAi } = chatActions;
  const reviewWithAi = useCallback(() => void runReviewWithAi(), [runReviewWithAi]);
  const setZoomLevel = useCallback((level: ZoomLevel) => zoomTo(level), [zoomTo]);
  useReviewKeys({ enabled: review.data !== undefined, stripRef, handlers });
  useReviewShortcutSheet();
  // The window closing asks about unsaved work for the whole app, and first takes what the columns have not handed over.
  useEffect(() => registerEditorFlush(flushColumnEdits), []);

  if (review.isPending) return <SectionLoading message="Opening the review…" />;
  // Only a review that never loaded is lost: one that failed to refresh keeps what it has.
  if (review.isLoadingError) {
    return (
      <ReviewUnavailable
        reviewId={reviewId}
        message={review.error.message}
        onLeave={leaveReview}
      />
    );
  }

  const clearFilter = { label: 'Clear filter', onClick: () => setEdited(EMPTY_FILTER) };

  let body: ReactNode;
  if (!list && files.isError) {
    body = <Notice action={clearFilter}>The filter couldn&apos;t be applied: {files.error.message}</Notice>;
  } else if (!list) {
    body = <SectionLoading message="Reading the changes…" />;
  } else if (list.total === 0) {
    body = <Notice>Nothing to review: {describeNoChanges(review.data.comparison)}.</Notice>;
  } else if (shown.length === 0) {
    body = (
      <Notice action={clearFilter}>
        All {list.total.toLocaleString()} {list.total === 1 ? 'file is' : 'files are'} hidden by the filter
      </Notice>
    );
  } else if (zoom === 'map') {
    body = (
      <MapGrid
        reviewId={reviewId}
        snapshotId={review.data.snapshot.id}
        files={shown}
        focusedPath={focusedPath}
        root={root}
        round={review.data.snapshot}
        onOpen={openFromMap}
      />
    );
  } else {
    body = (
      <ColumnStrip
        ref={stripRef}
        review={review.data}
        files={shown}
        zoom={zoom}
        keep={columnKeep}
        changeRequestUrl={changeRequestUrl}
        onAskChat={chatActions.askChat}
      />
    );
  }

  // The chat yields to the columns in a narrow window, and to the docked reader when a citation is open. Neither takes
  // what the columns need, which is more with the file list beside them.
  const columnsMin = fileListShown ? FILE_RAIL_PX + STRIP_READABLE_PX : STRIP_MIN_PX;
  const readerAvailableWidth = !chatOpen || wideChat ? rowWidth : Math.max(0, rowWidth - columnsMin);
  const readerCanDock = readerOpen && readerAvailableWidth >= READER_MIN_CHAT_WIDTH + READER_MIN_WIDTH;
  const dockedReaderWidth = readerCanDock
    ? Math.min(
        readerWidth,
        Math.max(
          READER_MIN_WIDTH,
          Math.min(READER_MAX_WIDTH, rowWidth * 0.6, readerAvailableWidth - READER_MIN_CHAT_WIDTH),
        ),
      )
    : 0;
  const activeReaderWidth = readerCanDock && readerFocused
    ? Math.max(dockedReaderWidth, readerAvailableWidth - READER_FOCUSED_CHAT_WIDTH)
    : dockedReaderWidth;
  const dockedChatFloor = readerCanDock && readerFocused
    ? Math.min(MIN_CHAT_PX, READER_FOCUSED_CHAT_WIDTH)
    : MIN_CHAT_PX;
  const baseChatMax = rowWidth ? Math.max(MIN_CHAT_PX, Math.min(MAX_CHAT_PX, rowWidth - columnsMin)) : MAX_CHAT_PX;
  const chatMax = readerCanDock
    ? Math.max(dockedChatFloor, Math.min(baseChatMax, readerAvailableWidth - activeReaderWidth))
    : baseChatMax;
  const chatPx = Math.min(chatWidth, chatMax);
  const chatColumn = chatOpen && (
    <>
      {!wideChat && chatSide === 'right' && (
        <SplitHandle
          label="Resize chat"
          width={chatPx}
          min={dockedChatFloor}
          max={chatMax}
          side={-1}
          onResize={setChatWidth}
          onReset={resetChatWidth}
        />
      )}
      <section
        aria-label="Chat about this review"
        data-expanded={wideChat || undefined}
        className={cn(
          'h-full border-border-subtle',
          wideChat ? 'min-w-0 flex-1' : 'shrink-0',
          !wideChat && (chatSide === 'right' ? 'border-l' : 'border-r'),
        )}
        style={wideChat ? undefined : { width: chatPx }}
      >
        <ReviewChat
          reviewId={reviewId}
          threads={threads}
          focusRequest={focusRequest}
          comparison={reviewComparison}
          lens={reviewLens}
          expanded={wideChat}
          onToggleExpand={toggleChatExpanded}
        />
      </section>
      {!wideChat && chatSide === 'left' && (
        <SplitHandle
          label="Resize chat"
          width={chatPx}
          min={dockedChatFloor}
          max={chatMax}
          side={1}
          onResize={setChatWidth}
          onReset={resetChatWidth}
        />
      )}
    </>
  );

  return (
    <ReviewChatActionsContext.Provider value={chatActions}>
      <div className="relative flex h-full min-h-0 min-w-0 flex-1 flex-col bg-bg">
        <h1 className="sr-only">{review.data.title}</h1>
        <ReviewToolbar
          review={review.data}
          list={list}
          filter={filter ?? EMPTY_FILTER}
          onFilterChange={setEdited}
          onPresetApply={applyPreset}
          filterRequest={filterRequest}
          onFilterRequestHandled={clearFilterRequest}
          refreshing={refreshing}
          onRefresh={refreshNow}
          onDeleted={leaveReview}
          fileListShown={fileListInView}
          onToggleFileList={toggleFileList}
          chatOpen={chatOpen}
          onToggleChat={toggleChat}
          onReviewWithAi={reviewWithAi}
          reviewWithAiBusy={chatActions.busy}
          editing={edit.editing}
          onToggleEdit={edit.toggle}
          editBlocked={edit.entering ? 'Reading the round again before Edit starts' : edit.blocked}
          editDirty={edit.dirty}
        />
        <StaleBanner
          review={review.data}
          onRefresh={refreshNow}
          refreshing={refreshing}
          note={edit.editing && editSaved ? 'Your saved edits join the review when you leave Edit or refresh.' : undefined}
        />
        {/* A row: the chat on its side, the columns, and a read-only column a chat reference opened. */}
        <div ref={setRow} className="flex min-h-0 flex-1">
          {chatSide === 'left' && chatColumn}
          {/* Hidden, not unmounted, when chat is expanded so editors, drafts and scroll survive. */}
          <div className={wideChat ? 'hidden' : 'flex min-h-0 min-w-0 flex-1'}>
            {/* It has nothing to show, and shows nothing, when the round has no files and no discussion lost its file. */}
            {fileListShown && (
              <FileRail
                reviewId={reviewId}
                snapshotId={review.data.snapshot.id}
                round={review.data.snapshot}
                root={root}
                files={shown}
                focusedPath={focusedPath}
                // On the map there is no strip to scroll: a file chosen in the list is zoomed into.
                onSelect={selectRailFile}
                onScrub={scrubRailFile}
              />
            )}
            <OverviewColumn ref={overviewRef} review={review.data} />
            <div ref={setBodyEl} tabIndex={-1} className="relative min-h-0 min-w-0 flex-1 outline-hidden">
              {body}
            </div>
            {reference && (
              <ReferenceColumn request={reference} reviewId={reviewId} root={root} onClose={closeReference} />
            )}
          </div>
          {chatSide === 'right' && chatColumn}
          <ReaderPane
            rowWidth={rowWidth}
            availableWidth={readerAvailableWidth}
            resetKey={`${reviewId}:${threads.activeId ?? ''}`}
            onFocusChange={setReaderFocused}
          />
        </div>
        <ReviewFooter
          review={review.data}
          files={shown}
          zoom={zoom}
          onZoom={setZoomLevel}
          codePx={codePx}
          onCodeSize={stepCode}
        />
        <SubmitReviewHost review={review.data} />
        {root !== null && <ReviewLeaveGuard reviewId={reviewId} root={root} />}
      </div>
    </ReviewChatActionsContext.Provider>
  );
}

/**
 * Review: git changes, one column per file. With `?review=<id>` it opens that
 * review; otherwise it is the start screen, with `?root=<path>` asking for one
 * repository by name.
 */
export function ReviewPage() {
  const [params] = useSearchParams();
  const reviewId = params.get('review');
  const root = params.get('root');
  // Explorer's switch to the Reviewer arrives with the folder and the file it was showing.
  const flipPath = params.get('path');
  const cycleToolbar = useReviewViewStore((state) => state.cycleToolbar);
  const open = useReview(reviewId);
  useReviewPaletteCommands({ root: open.data?.root ?? root, reviewOpen: reviewId !== null, onToggleToolbar: cycleToolbar });
  // A link to a change request pasted anywhere on the page opens it; with no host or token for it, the hosts are one click away.
  const [hostsOpen, setHostsOpen] = useState(false);
  const needHost = useCallback(() => setHostsOpen(true), []);
  usePasteChangeRequest({ root: open.data?.root ?? root, onNeedsHost: needHost });

  return (
    // The change request a review is linked to is read once, here, for everything under the page.
    <ForgeReviewProvider key={reviewId ?? ''} review={open.data}>
      {reviewId ? (
        <ReviewWorkspace key={reviewId} reviewId={reviewId} />
      ) : root !== null && flipPath !== null ? (
        <FlipIn key={`${root}:${flipPath}`} root={root} path={flipPath} line={params.get('line')} />
      ) : (
        <ReviewStart root={root} />
      )}
      {hostsOpen && <ForgeHostsDialog onClose={() => setHostsOpen(false)} />}
    </ForgeReviewProvider>
  );
}
