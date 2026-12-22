import { useEffect, useMemo, useRef, useState, type FocusEvent } from 'react';

import { CheckCheck, EyeOff, MessagesSquare, PanelLeft, RefreshCw, Sparkles, TriangleAlert } from 'lucide-react';

import { SurfaceSwitch } from '@/components/SurfaceSwitch';
import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { EditToggle } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { ComparisonTrigger } from './ComparisonTrigger';
import { FilterBar, type FilterEditRequest } from './FilterBar';
import { useForgeSyncState, useLinkedReview } from './forge/ForgeReviewContext';
import { ForgeToolbarItems } from './forge/ForgeToolbarItems';
import { LensPicker } from './LensPicker';
import { PresetMenu, PresetMenuDialogs, type PresetDialog } from './PresetMenu';
import { ReviewMenu, ReviewMenuDialogs, type ReviewDialog } from './ReviewMenu';
import { ViewControls } from './ViewControls';
import { useAcceptDrafts, useDiscussions } from '../api/discussions';
import { useReviewFiles } from '../api/queries';
import { reviewLensOf, reviewSourceKindOf, type DomainComparisonSpecDto, type ReviewSourceKindDto } from '../api/reviewTypes';
import { baseName, describeComparison } from '../model/comparison';
import { isGitSource, isSingleDocumentReview, sourceKindLabel } from '../model/contentKind';
import { draftIdsOf } from '../model/discussions';
import { activeRules, summarizeHidden, type Filter } from '../model/filter';
import { plural } from '../model/format';
import { shortcutFor } from '../model/keymap';
import { describeStaleness } from '../model/staleness';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore } from '../stores/reviewViewStore';

export interface ReviewToolbarProps {
  review: Wire.GitReviewDto;
  /** The files the backend returned for the filter in force; absent until the first list lands. */
  list: Wire.FileChangeListDto | undefined;
  filter: Filter;
  onFilterChange: (filter: Filter) => void;
  /** A preset was picked from the menu. */
  onPresetApply: (preset: Wire.PresetDto) => void;
  filterRequest: FilterEditRequest | null;
  /** The filter bar took up the request. */
  onFilterRequestHandled: () => void;
  refreshing: boolean;
  onRefresh: () => void;
  /** The review was deleted from the menu: leave the page that showed it. */
  onDeleted: () => void;
  /** The file list is beside the columns. In a narrow window the page may hold it back for the chat. */
  fileListShown: boolean;
  onToggleFileList: () => void;
  /** The chat column is shown. With `onToggleChat`, the toolbar has a button for it; without, none. */
  chatOpen?: boolean;
  onToggleChat?: () => void;
  /** "Review with AI" (design §10.9). Without it, no button. */
  onReviewWithAi?: () => void;
  /** The pass is being prepared: a second press would only duplicate it. */
  reviewWithAiBusy?: boolean;
  /** Edit mode is on (design §12.13). With `onToggleEdit`, the toolbar has the Review | Edit toggle; without, none. */
  editing?: boolean;
  onToggleEdit?: () => void;
  /** Why Edit can't be turned on, in words; `null` when it can. */
  editBlocked?: string | null;
  /** Some file has text that is not saved. */
  editDirty?: boolean;
}

/** A labelled button in a narrow bar keeps its icon; its words stay for screen readers and in its tooltip. */
const ICON_ONLY_NARROW = '@max-5xl:w-7 @max-5xl:px-0';
const LABEL_NARROW = '@max-5xl:sr-only';

function Totals({ review, truncated }: { review: Wire.GitReviewDto; truncated: boolean }) {
  return (
    <p className="flex shrink-0 items-center gap-1.5 text-xs tabular-nums text-text-secondary">
      <span className="text-success-fg">+{review.added.toLocaleString()}</span>
      <span className="text-danger-fg">−{review.removed.toLocaleString()}</span>
      {!review.statsComplete && (
        <Tooltip>
          <TooltipTrigger asChild>
            <span tabIndex={0} className="rounded-sm text-text-muted focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">
              so far
            </span>
          </TooltipTrigger>
          <TooltipContent side="bottom">
            Lines are counted when a file is first opened, so these totals can only grow until every file has been.
          </TooltipContent>
        </Tooltip>
      )}
      <span aria-hidden="true">·</span>
      <span>{plural(review.filesChanged, 'file', 'files')}</span>
      {truncated && (
        <Tooltip>
          <TooltipTrigger asChild>
            <span
              tabIndex={0}
              role="img"
              aria-label="Not every changed file is listed"
              className="inline-flex rounded-sm text-warning-fg focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <TriangleAlert className="h-3.5 w-3.5" aria-hidden="true" />
            </span>
          </TooltipTrigger>
          <TooltipContent side="bottom">
            Review lists a limited number of files and this change set has more. Filters narrow the list.
          </TooltipContent>
        </Tooltip>
      )}
    </p>
  );
}

/**
 * The review's toolbar (design §12.5), in three states the reader cycles with
 * ⌘\: both rows, the first row with the filter summed up, or hidden, which
 * a hover at the top edge reveals over the columns. The dialogs its menus open
 * are kept here, outside the rows: a hidden toolbar folds when focus leaves it
 * for a dialog, and the dialog must not go with it.
 */
export function ReviewToolbar({
  review,
  list,
  filter,
  onFilterChange,
  onPresetApply,
  filterRequest,
  onFilterRequestHandled,
  refreshing,
  onRefresh,
  onDeleted,
  fileListShown,
  onToggleFileList,
  chatOpen = false,
  onToggleChat,
  onReviewWithAi,
  reviewWithAiBusy = false,
  editing = false,
  onToggleEdit,
  editBlocked = null,
  editDirty = false,
}: ReviewToolbarProps) {
  const toolbar = useReviewViewStore((state) => state.toolbar);
  const hideResolved = useDiscussionViewStore((state) => state.hideResolved);
  const toggleHideResolved = useDiscussionViewStore((state) => state.toggleHideResolved);
  // The model's drafts wait for the reader to accept them: one button takes them all, from the review's own list.
  const drafting = review.draftComments > 0;
  const drafts = useDiscussions(review.id, null, drafting);
  const acceptDrafts = useAcceptDrafts();
  const draftIds = draftIdsOf(drafts.data ?? []);
  const [peeking, setPeeking] = useState(false);
  const [reviewDialog, setReviewDialog] = useState<ReviewDialog | null>(null);
  const [presetDialog, setPresetDialog] = useState<PresetDialog | null>(null);
  const overlay = useRef<HTMLElement>(null);
  const pointerInside = useRef(false);

  const files = useMemo(() => list?.files ?? [], [list]);
  // Flipping to Explorer carries the file the reader is in and, when they picked lines of its new version, the first of them.
  const focusedPath = useReviewViewStore((state) => state.focusedPath);
  const selection = useReviewViewStore((state) => state.selection);
  const focusedFile = files.find((file) => file.path === focusedPath);
  const flipPath = focusedFile && focusedFile.status !== 'deleted' ? focusedFile.path : null;
  const flipLine = flipPath !== null && selection?.path === flipPath && selection.side === 'head' ? selection.startLine : null;
  const hiddenBy = list?.hiddenBy ?? [];
  // A language rule would narrow its own choices to the languages it leaves. With one in force they come from the
  // files the other rules leave; without one, that is the list shown, which is read already.
  const languageRule = filter.languages !== null;
  const withoutLanguage = useMemo<Filter>(() => ({ ...filter, languages: null }), [filter]);
  const others = useReviewFiles(review.id, languageRule && list ? review.snapshot.id : null, withoutLanguage);
  const choosable = languageRule && others.data?.snapshotId === review.snapshot.id ? others.data.files : files;
  const languages = useMemo(() => {
    const seen = new Set<string>();
    for (const file of choosable) if (file.language) seen.add(file.language);
    return [...seen].sort((a, b) => a.localeCompare(b));
  }, [choosable]);
  const comparison = review.comparison as DomainComparisonSpecDto;
  const sourceKind = reviewSourceKindOf({
    sourceKind: (review as { sourceKind?: ReviewSourceKindDto }).sourceKind,
    comparison,
  });
  const lens = reviewLensOf(review as { lens?: ReturnType<typeof reviewLensOf> });
  const gitSource = isGitSource(sourceKind);
  const singleDoc = isSingleDocumentReview(comparison);
  const comparisonSummary = describeComparison(comparison);

  const viewed = files.filter((file) => file.viewed === 'yes').length;
  const linked = useLinkedReview();
  // A linked review is out of date too when its host has new commits, though nothing on disk moved.
  const forgeMoved = useForgeSyncState()?.headMoved === true;
  const localStale = describeStaleness(review.staleness);
  const stale = localStale ?? (forgeMoved ? 'The change request has new commits' : null);
  const staleBannerVisible = localStale !== null && toolbar !== 'hidden';
  const hasWorkflowActions = Boolean((gitSource && linked) || drafting || onReviewWithAi);
  const rules = activeRules(filter).length;
  const hidden = summarizeHidden(hiddenBy).total;
  const refreshKey = shortcutFor('refresh');
  const refreshTitle = `${stale ?? 'Resolve the comparison again'}${refreshKey ? ` (${refreshKey})` : ''}`;
  const chatKey = shortcutFor('toggleChat');

  // A toolbar shown over the columns is a state of the hidden one only.
  useEffect(() => setPeeking(false), [toolbar]);

  /** The hidden toolbar folds away again unless the pointer is on it, or something in it is open or focused. */
  const settle = () => {
    const bar = overlay.current;
    const inUse = bar && (bar.contains(document.activeElement) || bar.querySelector('[aria-expanded="true"]'));
    if (!pointerInside.current && !inUse) setPeeking(false);
  };

  const onBlur = (event: FocusEvent<HTMLElement>) => {
    if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
    settle();
  };

  const divider = <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle @max-3xl:hidden" />;

  const rowOne = (
    <div className="flex min-h-10 flex-wrap items-center gap-x-1.5 gap-y-1 px-3 py-1">
      <IconButton label="File list" active={fileListShown} onClick={onToggleFileList}>
        <PanelLeft />
      </IconButton>
      {divider}
      {gitSource ? (
        <>
          <span
            className="max-w-[140px] shrink-0 truncate text-ui font-medium text-text-secondary"
            title={review.root ?? undefined}
          >
            {baseName(review.root)}
          </span>
          <span aria-hidden="true" className="shrink-0 text-text-muted">
            /
          </span>
          <ComparisonTrigger review={review} />
          <Totals review={review} truncated={review.snapshot.truncated || (list?.truncated ?? false)} />
        </>
      ) : (
        <>
          <span className="shrink-0 rounded-full bg-accent-muted px-2 py-0.5 text-xxs font-medium text-accent">
            {sourceKindLabel(sourceKind)}
          </span>
          <span
            className="min-w-0 max-w-[260px] shrink truncate text-ui font-medium text-text-primary @6xl:max-w-[360px]"
            title={comparisonSummary}
          >
            {review.title}
          </span>
          {comparisonSummary !== review.title && (
            <span className="hidden max-w-[220px] truncate text-xs text-text-muted @5xl:inline" title={comparisonSummary}>
              {comparisonSummary}
            </span>
          )}
          {singleDoc ? (
            <p className="shrink-0 text-xs tabular-nums text-text-muted">
              {plural(review.filesChanged, 'document', 'documents')}
            </p>
          ) : (
            <Totals review={review} truncated={review.snapshot.truncated || (list?.truncated ?? false)} />
          )}
        </>
      )}
      {list && (
        // What a filter hides is not counted here: the backend counts files, not which of them were viewed.
        // Kept in DOM for toolbar screen-reader / text parity; visible on wide bars (ReviewFooter always displays it below).
        <p
          className="sr-only @7xl:not-sr-only shrink-0 whitespace-nowrap text-xs tabular-nums text-text-muted"
          title={hidden > 0 ? 'Counted among the files the filter shows' : undefined}
        >
          {viewed.toLocaleString()} of {files.length.toLocaleString()} {hidden > 0 && 'shown '}viewed
        </p>
      )}
      {gitSource && <ForgeToolbarItems part="status" onRefresh={onRefresh} refreshing={refreshing} />}
      {toolbar === 'compact' && (
        <p className="min-w-0 truncate text-xs text-text-muted">
          {rules === 0 ? 'No filter' : `Filter: ${plural(rules, 'rule', 'rules')}`}
          {hidden > 0 && ` · ${hidden.toLocaleString()} hidden`}
        </p>
      )}
      {/* One group: a bar too narrow for both puts the actions on a line of their own, not the last of them. */}
      <div className="ml-auto flex flex-wrap items-center justify-end gap-x-1.5 gap-y-1">
        <LensPicker reviewId={review.id} value={lens} />
        {hasWorkflowActions && (
          <>
            {gitSource && <ForgeToolbarItems part="overview" onRefresh={onRefresh} refreshing={refreshing} />}
            {drafting && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={acceptDrafts.isPending || draftIds.length === 0}
                title="Make the model's drafts your comments"
                onClick={() => acceptDrafts.mutate({ reviewId: review.id, commentIds: draftIds })}
              >
                <CheckCheck aria-hidden="true" />
                Accept all drafts ({review.draftComments})
              </Button>
            )}
            {onReviewWithAi && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={reviewWithAiBusy}
                title="Review with AI"
                onClick={onReviewWithAi}
                className={ICON_ONLY_NARROW}
              >
                <Sparkles aria-hidden="true" />
                <span className={LABEL_NARROW}>Review with AI</span>
              </Button>
            )}
            {divider}
          </>
        )}
        <IconButton label="Hide resolved discussions" active={hideResolved} onClick={toggleHideResolved}>
          <EyeOff />
        </IconButton>
        <Button
          type="button"
          variant={stale && !staleBannerVisible ? 'default' : 'outline'}
          size="sm"
          disabled={refreshing}
          title={refreshTitle}
          onClick={onRefresh}
          className={cn(!refreshing && !(stale && !staleBannerVisible) && '@max-7xl:w-7 @max-7xl:px-0')}
        >
          <RefreshCw aria-hidden="true" className={cn(refreshing && 'animate-spin')} />
          <span className={cn(!refreshing && !(stale && !staleBannerVisible) && '@max-7xl:sr-only')}>
            {refreshing ? 'Refreshing…' : 'Refresh'}
          </span>
        </Button>
        {divider}
        {(gitSource || review.root !== null) && (
          <SurfaceSwitch current="reviewer" target={{ root: review.root, path: flipPath, line: flipLine }} />
        )}
        {onToggleEdit && <EditToggle editing={editing} onToggle={onToggleEdit} disabledReason={editBlocked} dirty={editDirty} />}
        {/* Kept together, so the menu never wraps onto a line by itself. */}
        <div className="flex shrink-0 items-center gap-1.5">
          {onToggleChat && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              aria-pressed={chatOpen}
              title={`Show or hide the chat${chatKey ? ` (${chatKey})` : ''}`}
              onClick={onToggleChat}
              className={ICON_ONLY_NARROW}
            >
              <MessagesSquare aria-hidden="true" />
              <span className={LABEL_NARROW}>Chat</span>
            </Button>
          )}
          <ReviewMenu review={review} onOpen={setReviewDialog} />
        </div>
      </div>
    </div>
  );

  const rowTwo = (
    <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5 border-t border-border-subtle px-3 py-1.5">
      {/* Room for Filter and Presets side by side: with less, the view controls take the next line. */}
      <div className="flex min-w-44 flex-1 flex-wrap items-center gap-1.5">
        <FilterBar
          filter={filter}
          onChange={onFilterChange}
          languages={languages}
          hiddenBy={hiddenBy}
          request={filterRequest}
          onRequestHandled={onFilterRequestHandled}
        />
        {divider}
        <PresetMenu root={review.root} filter={filter} onApply={onPresetApply} onOpen={setPresetDialog} />
      </div>
      <ViewControls review={review} activePath={focusedFile?.path ?? files[0]?.path ?? null} className="max-w-full shrink-0" />
    </div>
  );

  const dialogs = (
    <>
      <ReviewMenuDialogs
        review={review}
        dialog={reviewDialog}
        onClose={() => setReviewDialog(null)}
        onDeleted={onDeleted}
      />
      <PresetMenuDialogs
        root={review.root}
        repositoryName={baseName(review.root)}
        filter={filter}
        dialog={presetDialog}
        onClose={() => setPresetDialog(null)}
      />
    </>
  );

  if (toolbar === 'hidden') {
    // A zero-height anchor, so the columns keep their room and the toolbar
    // covers them while it is shown.
    return (
      <div className="relative z-30 h-0 shrink-0">
        <div
          className="review-toolbar-edge"
          aria-hidden="true"
          onMouseEnter={() => {
            pointerInside.current = true;
            setPeeking(true);
          }}
          onMouseLeave={() => {
            pointerInside.current = false;
          }}
        />
        {peeking && (
          <header
            ref={overlay}
            aria-label="Review toolbar"
            className="review-toolbar review-toolbar-overlay @container border-b border-border-subtle bg-surface"
            onMouseEnter={() => {
              pointerInside.current = true;
            }}
            onMouseLeave={() => {
              pointerInside.current = false;
              settle();
            }}
            onBlur={onBlur}
          >
            {rowOne}
            {rowTwo}
          </header>
        )}
        {dialogs}
      </div>
    );
  }

  return (
    <>
      <header aria-label="Review toolbar" className="review-toolbar @container shrink-0 border-b border-border-subtle bg-surface">
        {rowOne}
        {toolbar === 'full' && rowTwo}
      </header>
      {dialogs}
    </>
  );
}
