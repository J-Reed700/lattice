import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useSearchParams } from 'react-router';

import { SectionLoading } from '@/components/LoadingState';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { ColumnStrip, type ColumnStripHandle } from './ColumnStrip';
import { FileRail } from './FileRail';
import { ReviewStart } from './ReviewStart';
import { ReviewToolbar } from './ReviewToolbar';
import { ReviewUnavailable } from './ReviewUnavailable';
import { StaleBanner } from './StaleBanner';
import { useReviewEvents } from '../api/events';
import { useRefreshReview, useReview, useReviewFiles, useStatsRefresh } from '../api/queries';
import { useRepositoryFilter } from '../hooks/useRepositoryFilter';
import { useReviewKeys } from '../hooks/useReviewKeys';
import { useReviewPaletteCommands } from '../hooks/useReviewPaletteCommands';
import { useReviewShortcutSheet } from '../hooks/useReviewShortcutSheet';
import { describeNoChanges } from '../model/comparison';
import { EMPTY_FILTER, type Filter } from '../model/filter';
import { REVIEW_START_PATH } from '../model/paths';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { FilterEditRequest } from './FilterBar';
import type { ReviewActionHandlers } from '../model/keymap';

import './review.css';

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
  const review = useReview(reviewId);
  const refresh = useRefreshReview();
  // The repository's starting filter is read once its review is; the filter then belongs to this page.
  const { starting, remember } = useRepositoryFilter(review.data ? review.data.root : undefined);
  /** What a person set the filter to. It lives here, not in the URL, and starts afresh for each review. */
  const [edited, setEdited] = useState<Filter | null>(null);
  const filter = edited ?? starting;
  const [filterRequest, setFilterRequest] = useState<FilterEditRequest | null>(null);
  const clearFilterRequest = useCallback(() => setFilterRequest(null), []);
  const snapshotId = review.data?.snapshot.id ?? null;
  const files = useReviewFiles(reviewId, filter ? snapshotId : null, filter ?? EMPTY_FILTER);
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const fileRailOpen = useReviewViewStore((state) => state.fileRailOpen);
  const resetSession = useReviewViewStore((state) => state.resetSession);
  const setSelection = useReviewViewStore((state) => state.setSelection);
  const cycleToolbar = useReviewViewStore((state) => state.cycleToolbar);
  const toggleDiffMode = useReviewViewStore((state) => state.toggleDiffMode);
  const toggleWrap = useReviewViewStore((state) => state.toggleWrap);
  const { mutate: refreshReview, isPending: refreshing } = refresh;
  useStatsRefresh(reviewId, snapshotId, review.data?.statsComplete);
  // The repository moving on, and discussions written elsewhere, arrive as events while the review is open.
  useReviewEvents(reviewId);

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

  // Collapsed columns, the focus and the selection belong to the review just left.
  useEffect(() => resetSession(), [resetSession, reviewId]);
  // A selection is lines of one round.
  useEffect(() => setSelection(null), [setSelection, snapshotId]);

  const refreshNow = useCallback(
    () =>
      refreshReview(
        { reviewId },
        { onError: (error) => toast.error("Couldn't refresh the review", { message: error.message }) },
      ),
    [refreshReview, reviewId],
  );

  const stale = review.data?.staleness.stale === true;
  const handlers = useMemo<ReviewActionHandlers>(
    () => ({
      cycleToolbar,
      toggleDiffMode,
      toggleWrap,
      filterPath: () => {
        // The path filter lives on the toolbar's second row.
        useReviewViewStore.setState({ toolbar: 'full' });
        setFilterRequest({ kind: 'pathText' });
      },
      // The key refreshes when the review says it is stale (design §12.8); the toolbar's button can be pressed any time.
      refresh: () => {
        if (stale && !refreshing) refreshNow();
      },
    }),
    [cycleToolbar, refreshNow, refreshing, stale, toggleDiffMode, toggleWrap],
  );
  const applyPreset = useCallback(
    (preset: Wire.PresetDto) => {
      setEdited(preset.filter);
      remember(preset);
    },
    [remember],
  );
  useReviewKeys({ enabled: review.data !== undefined, stripRef, handlers });
  useReviewShortcutSheet();

  if (review.isPending) return <SectionLoading message="Opening the review…" />;
  // Only a review that never loaded is lost: one that failed to refresh keeps what it has.
  if (review.isLoadingError) {
    return (
      <ReviewUnavailable
        reviewId={reviewId}
        message={review.error.message}
        onLeave={() => navigate(REVIEW_START_PATH)}
      />
    );
  }

  // While a new round's files are read, the last round's list is still held; its columns are not this round's.
  const list = files.data?.snapshotId === snapshotId ? files.data : undefined;
  const shown = list?.files ?? [];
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
  } else {
    body = <ColumnStrip ref={stripRef} review={review.data} files={shown} />;
  }

  return (
    <div className="relative flex h-full min-h-0 min-w-0 flex-1 flex-col bg-bg">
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
        onDeleted={() => navigate(REVIEW_START_PATH)}
      />
      <StaleBanner review={review.data} onRefresh={refreshNow} refreshing={refreshing} />
      {/* A row whose strip grows: the chat column joins it later. */}
      <div className="flex min-h-0 flex-1">
        {/* It has nothing to show, and shows nothing, when the round has no files and no discussion lost its file. */}
        {fileRailOpen && (
          <FileRail
            reviewId={reviewId}
            files={shown}
            focusedPath={focusedPath}
            onSelect={(path) => stripRef.current?.scrollToPath(path)}
          />
        )}
        <div className="relative min-h-0 min-w-0 flex-1">{body}</div>
      </div>
    </div>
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
  const cycleToolbar = useReviewViewStore((state) => state.cycleToolbar);
  const open = useReview(reviewId);
  useReviewPaletteCommands({ root: open.data?.root ?? root, reviewOpen: reviewId !== null, onToggleToolbar: cycleToolbar });

  return reviewId ? <ReviewWorkspace key={reviewId} reviewId={reviewId} /> : <ReviewStart root={root} />;
}
