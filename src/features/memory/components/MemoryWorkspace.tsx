import { useCallback, useEffect, useMemo, useState } from 'react';

import {
  Brain,
  CheckCircle2,
  Filter,
  Inbox,
  Plus,
  RotateCcw,
  Search,
  Trash2,
  X,
} from 'lucide-react';

import { EmptyState } from '@/components/EmptyState';
import { Button, Input, Popover, PopoverContent, PopoverTrigger } from '@/components/ui';
import {
  useHubHostStatusQuery,
  useHubPendingProposalCountQuery,
  useHubSpokeStatusQuery,
} from '@/features/hub/api/queries';
import {
  useIsMemoryCommandRunning,
  useMemoryCatalogInfiniteQuery,
  useMemoryMutations,
  useMemorySummaryCountsQuery,
} from '@/features/memory/api/queries';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { useDebounce } from '@/hooks/useDebounce';
import type { MemoryCatalogItemDto, MemoryCatalogRequestDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { ALL_MEMORY_KINDS, MEMORY_ORIGIN_LABELS } from '@/shared/memory/formatters';
import { toast } from '@/stores/toastStore';

import { MemoryComposerDialog } from './MemoryComposerDialog';
import { MemoryInspectorDrawer } from './MemoryInspectorDrawer';
import { MemoryList } from './MemoryList';
import { MemoryProposalInbox } from './MemoryProposalInbox';
import { MemorySidebar, type MemorySidebarView } from './MemorySidebar';

const plural = (count: number) => `${count} memor${count === 1 ? 'y' : 'ies'}`;

const CHANGED_ELSEWHERE = 'Something else changed or removed it first.';

/** How each bulk action reports what it did, and why it may have left some out. */
const BULK_WORDING = {
  verify: { done: 'Checked', skippedBecause: CHANGED_ELSEWHERE },
  forget: { done: 'Forgot', skippedBecause: CHANGED_ELSEWHERE },
  restore: {
    done: 'Restored',
    skippedBecause: 'A memory replaced by a correction or removed on the Hub can’t be restored.',
  },
};

export function MemoryWorkspace() {
  const navigate = useAppNavigate();
  const [view, setView] = useState<MemorySidebarView>({ kind: 'active' });
  const [searchText, setSearchText] = useState('');
  const searchQuery = useDebounce(searchText.trim(), 220);
  const [kindFilter, setKindFilter] = useState<string[]>([]);
  const [originFilter, setOriginFilter] = useState<string[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [checkedIds, setCheckedIds] = useState<Set<string>>(() => new Set());
  const [composerOpen, setComposerOpen] = useState(false);
  const [editingItem, setEditingItem] = useState<MemoryCatalogItemDto | null>(null);

  const countsQuery = useMemorySummaryCountsQuery();
  const pendingCountQuery = useHubPendingProposalCountQuery();
  const hostStatusQuery = useHubHostStatusQuery();
  const spokeStatusQuery = useHubSpokeStatusQuery();
  const { applyCommand, bulkCommand } = useMemoryMutations();
  const isBusy = useIsMemoryCommandRunning();

  const catalogFilter = useMemo<Omit<MemoryCatalogRequestDto, 'cursor'>>(() => {
    const lifecycle =
      view.kind === 'needs_verification'
        ? 'needs_verification'
        : view.kind === 'expiring_soon'
          ? 'expiring_soon'
          : view.kind === 'archived'
            ? 'archived'
            : 'active';
    const scope = view.kind === 'personal' ? 'personal' : 'all';
    const spaceId = view.kind === 'space' ? view.spaceId : null;
    return {
      text: searchQuery || null,
      lifecycle,
      scope,
      spaceId,
      kinds: kindFilter.length > 0 ? kindFilter : null,
      origins: originFilter.length > 0 ? originFilter : null,
      pageSize: 50,
    };
  }, [view, searchQuery, kindFilter, originFilter]);

  const catalogQuery = useMemoryCatalogInfiniteQuery(catalogFilter, view.kind !== 'proposals');
  const items = useMemo(
    () => catalogQuery.data?.pages.flatMap((p) => p.items) ?? [],
    [catalogQuery.data],
  );
  // A bulk action only ever reaches memories the list is showing, and anything
  // hidden by a search or filter is pruned from checkedIds so it never silently
  // resurrects as selected when the filter is later cleared.
  const selected = useMemo(
    () => items.filter((item) => checkedIds.has(item.id)),
    [items, checkedIds],
  );
  // The archive also holds memories that are scheduled, expired or replaced, so
  // what can be done depends on each memory and not on the view.
  const heldIds = selected
    .filter((item) => item.state === 'active' && !item.forgotten)
    .map((item) => item.id);
  const restorableIds = selected
    .filter((item) => item.forgotten && !item.supersededBy)
    .map((item) => item.id);
  const bulkLabel = (action: string, ids: string[]) =>
    ids.length === selected.length ? action : `${action} ${ids.length}`;
  useEffect(() => {
    if (catalogQuery.isPending || catalogQuery.isFetching) return;
    setCheckedIds((prev) => {
      if (prev.size === 0) return prev;
      const visible = new Set(items.map((item) => item.id));
      let changed = false;
      const next = new Set<string>();
      for (const id of prev) {
        if (visible.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [items, catalogQuery.isPending, catalogQuery.isFetching]);
  const { fetchNextPage } = catalogQuery;
  const loadMore = useCallback(() => void fetchNextPage(), [fetchNextPage]);
  const spaces = countsQuery.data?.bySpace ?? [];
  const pendingProposals = pendingCountQuery.data ?? 0;

  const heading =
    view.kind === 'active'
      ? 'All active memories'
      : view.kind === 'proposals'
        ? 'Proposals inbox'
        : view.kind === 'personal'
          ? 'Personal memories'
          : view.kind === 'needs_verification'
            ? 'Needs verification'
            : view.kind === 'expiring_soon'
              ? 'Expiring soon'
              : view.kind === 'archived'
                ? 'Archived & forgotten'
                : view.spaceName;

  const selectView = (next: MemorySidebarView) => {
    setView(next);
    setCheckedIds(new Set());
    setSelectedId(null);
  };

  const toggleChecked = (id: string) => {
    setCheckedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleFilterValue = (list: string[], value: string, setter: (next: string[]) => void) => {
    setter(list.includes(value) ? list.filter((x) => x !== value) : [...list, value]);
  };

  const handleBulk = async (action: 'verify' | 'forget' | 'restore', memoryIds: string[]) => {
    try {
      const res = await bulkCommand.mutateAsync({
        action,
        memoryIds,
        scope: null,
        spaceId: null,
      });
      const { done, skippedBecause } = BULK_WORDING[action];
      if (res.failure) {
        // The selection stays for another try; the list drops what it no longer shows.
        toast.error(
          res.updatedCount === 0
            ? 'No memories were changed'
            : `${done} ${plural(res.updatedCount)}; the rest were not changed`,
          { message: res.failure },
        );
        return;
      }
      setCheckedIds(new Set());
      const skipped = res.skippedIds.length;
      const skippedNote = `${plural(skipped)} could not be changed. ${skippedBecause}`;
      if (res.updatedCount === 0) {
        toast.error('No memories were changed', { message: skippedNote });
      } else {
        toast.success(
          `${done} ${plural(res.updatedCount)}`,
          skipped > 0 ? { message: skippedNote } : undefined,
        );
      }
    } catch (error) {
      toast.error('Bulk action failed', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const handleQuickAction = async (
    item: MemoryCatalogItemDto,
    action: 'verify' | 'restore',
  ) => {
    try {
      await applyCommand.mutateAsync({
        action,
        memoryId: item.id,
        text: null,
        scope: null,
        spaceId: null,
        validFrom: null,
        validUntil: null,
      });
    } catch (error) {
      toast.error('Could not update memory', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const activeFilterCount = kindFilter.length + originFilter.length;
  const isNarrowed = activeFilterCount > 0 || searchQuery !== '';

  return (
    <div className="relative flex h-full min-w-0 bg-bg">
      <MemorySidebar
        view={view}
        onSelectView={selectView}
        counts={countsQuery.data}
        pendingProposals={pendingProposals}
        hostStatus={hostStatusQuery.data}
        spokeStatus={spokeStatusQuery.data}
        hubStatusFailed={hostStatusQuery.isError || spokeStatusQuery.isError}
        onOpenHubSettings={() => navigate('/settings?tab=memory-hub')}
      />

      <main className="relative flex min-w-0 flex-1 flex-col">
        {/* Clean editorial header */}
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border-subtle px-6 py-4">
          <div className="min-w-0">
            <h1 className="font-serif text-xl font-semibold tracking-tight text-text-primary">
              {heading}
            </h1>
          </div>

          <Button
            size="sm"
            onClick={() => {
              setEditingItem(null);
              setComposerOpen(true);
            }}
          >
            <Plus className="mr-1.5 h-3.5 w-3.5" />
            Remember
          </Button>
        </header>

        {/* Search + progressive-disclosure Filter bar */}
        {view.kind !== 'proposals' && (
          <div className="flex flex-wrap items-center gap-2 border-b border-border-subtle px-6 py-2.5">
            <div className="relative min-w-[220px] flex-1">
              <Search
                className="pointer-events-none absolute top-1/2 left-2.5 z-10 h-3.5 w-3.5 -translate-y-1/2 text-text-muted"
                aria-hidden="true"
              />
              <Input
                value={searchText}
                onChange={(e) => setSearchText(e.target.value)}
                placeholder="Search memories…"
                aria-label="Search memories"
                className="h-8 pl-8 text-xs"
              />
            </div>

            <Popover>
              <PopoverTrigger asChild>
                <Button variant="outline" size="sm" className="h-8 gap-1.5 text-xs">
                  <Filter className="h-3.5 w-3.5" />
                  Filter
                  {activeFilterCount > 0 && (
                    <span className="rounded-full bg-accent px-1.5 text-xxs text-accent-fg">
                      {activeFilterCount}
                    </span>
                  )}
                </Button>
              </PopoverTrigger>
              <PopoverContent align="end" className="w-72 space-y-3 p-3">
                <div>
                  <p className="mb-1.5 text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                    Kind
                  </p>
                  <div className="flex flex-wrap gap-1.5">
                    {ALL_MEMORY_KINDS.map((k) => {
                      const on = kindFilter.includes(k.value);
                      return (
                        <button
                          key={k.value}
                          type="button"
                          aria-pressed={on}
                          onClick={() => toggleFilterValue(kindFilter, k.value, setKindFilter)}
                          className={cn(
                            'rounded-md border px-2 py-0.5 text-xxs transition-colors',
                            on
                              ? 'border-accent bg-accent/15 font-medium text-accent'
                              : 'border-border-subtle text-text-secondary hover:bg-[hsl(var(--text-primary)/0.04)]',
                          )}
                        >
                          {k.label}
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div>
                  <p className="mb-1.5 text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                    Origin
                  </p>
                  <div className="flex flex-wrap gap-1.5">
                    {Object.entries(MEMORY_ORIGIN_LABELS).map(([key, label]) => {
                      const on = originFilter.includes(key);
                      return (
                        <button
                          key={key}
                          type="button"
                          aria-pressed={on}
                          onClick={() => toggleFilterValue(originFilter, key, setOriginFilter)}
                          className={cn(
                            'rounded-md border px-2 py-0.5 text-xxs transition-colors',
                            on
                              ? 'border-accent bg-accent/15 font-medium text-accent'
                              : 'border-border-subtle text-text-secondary hover:bg-[hsl(var(--text-primary)/0.04)]',
                          )}
                        >
                          {label}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {activeFilterCount > 0 && (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-7 w-full text-xs"
                    onClick={() => {
                      setKindFilter([]);
                      setOriginFilter([]);
                    }}
                  >
                    Clear filters
                  </Button>
                )}
              </PopoverContent>
            </Popover>
          </div>
        )}

        {view.kind === 'active' && pendingProposals > 0 && (
          <div className="px-6 pt-4">
            <div className="mx-auto flex max-w-3xl items-center justify-between gap-3 rounded-xl border border-accent/30 bg-accent/8 px-4 py-2.5">
              <div className="flex items-center gap-2 text-xs text-text-primary">
                <Inbox className="h-4 w-4 shrink-0 text-accent" />
                <span>
                  <strong>{pendingProposals}</strong> memory proposal
                  {pendingProposals === 1 ? '' : 's'} waiting for review.
                </span>
              </div>
              <Button size="sm" variant="outline" onClick={() => selectView({ kind: 'proposals' })}>
                Review inbox
              </Button>
            </div>
          </div>
        )}

        {view.kind !== 'proposals' && items.length > 0 ? (
          <>
            {catalogQuery.error && !catalogQuery.isFetchNextPageError && (
              <div
                role="alert"
                className="mx-6 mt-3 flex items-center justify-between gap-3 rounded-lg border border-danger-fg/30 bg-danger/10 px-3.5 py-2 text-xs text-danger-fg"
              >
                <span>Could not refresh memories: {catalogQuery.error.message}</span>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void catalogQuery.refetch()}
                >
                  Retry
                </Button>
              </div>
            )}
            <MemoryList
              // A new view or search starts at its top.
              key={JSON.stringify(catalogFilter)}
              items={items}
              selectedId={selectedId}
              checkedIds={checkedIds}
              hasMore={catalogQuery.hasNextPage}
              isLoadingMore={catalogQuery.isFetchingNextPage}
              loadMoreError={
                catalogQuery.isFetchNextPageError ? catalogQuery.error.message : null
              }
              onLoadMore={loadMore}
              onOpen={setSelectedId}
              onToggleChecked={toggleChecked}
              onQuickAction={(item, action) => void handleQuickAction(item, action)}
              actionsDisabled={isBusy}
            />
          </>
        ) : (
          <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
            <div className="mx-auto max-w-3xl">
              {view.kind === 'proposals' ? (
                <MemoryProposalInbox />
              ) : catalogQuery.isPending ? (
                <p role="status" className="py-10 text-center text-xs text-text-muted">
                  Loading memories…
                </p>
              ) : catalogQuery.error ? (
                <div
                  role="alert"
                  className="rounded-xl border border-danger/30 bg-danger/5 p-6 text-center"
                >
                  <p className="text-xs text-danger-fg">{catalogQuery.error.message}</p>
                  <Button
                    size="sm"
                    variant="outline"
                    className="mt-3"
                    onClick={() => void catalogQuery.refetch()}
                  >
                    Retry
                  </Button>
                </div>
              ) : (
                <EmptyState
                  icon={<Brain strokeWidth={1.75} aria-hidden="true" />}
                  title={isNarrowed ? 'No memories match' : 'No memories here yet'}
                  description={
                    isNarrowed
                      ? 'Try another search or clear the filters.'
                      : 'Add one yourself, or let Lattice learn them from your chats.'
                  }
                />
              )}
            </div>
          </div>
        )}

        {/* Contextual floating bulk action bar */}
        {selected.length > 0 && (
          <div className="pointer-events-none absolute right-6 bottom-5 left-6 flex justify-center">
            <div className="pointer-events-auto flex items-center gap-2 rounded-xl border border-border-default bg-surface px-3.5 py-2 shadow-lg">
              <span className="text-xs font-medium text-text-primary tabular-nums">
                {selected.length} selected
              </span>
              <div className="mx-1 h-4 w-px bg-border-subtle" />
              {heldIds.length > 0 && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={isBusy}
                  onClick={() => void handleBulk('verify', heldIds)}
                >
                  <CheckCircle2 className="mr-1 h-3.5 w-3.5" />
                  {bulkLabel('Check', heldIds)}
                </Button>
              )}
              {restorableIds.length > 0 && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={isBusy}
                  onClick={() => void handleBulk('restore', restorableIds)}
                >
                  <RotateCcw className="mr-1 h-3.5 w-3.5" />
                  {bulkLabel('Restore', restorableIds)}
                </Button>
              )}
              {heldIds.length > 0 && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="text-danger-fg"
                  disabled={isBusy}
                  onClick={() => void handleBulk('forget', heldIds)}
                >
                  <Trash2 className="mr-1 h-3.5 w-3.5" />
                  {bulkLabel('Forget', heldIds)}
                </Button>
              )}
              {heldIds.length === 0 && restorableIds.length === 0 && (
                <span className="text-xs text-text-muted">Replaced memories can’t be changed.</span>
              )}
              <button
                type="button"
                aria-label="Clear selection"
                onClick={() => setCheckedIds(new Set())}
                className="ml-1 rounded p-1 text-text-muted hover:text-text-primary"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        )}
      </main>

      <MemoryInspectorDrawer
        memoryId={selectedId}
        spaces={spaces}
        spacesLoaded={countsQuery.data !== undefined}
        onClose={() => setSelectedId(null)}
        onEdit={(item) => {
          setEditingItem(item);
          setComposerOpen(true);
        }}
        onOpenConversation={(conversationId) => {
          navigate(`/chat?conversationId=${encodeURIComponent(conversationId)}`);
        }}
      />

      <MemoryComposerDialog
        isOpen={composerOpen}
        onClose={() => {
          setComposerOpen(false);
          setEditingItem(null);
        }}
        onSaved={(itemId) => {
          if (editingItem) setSelectedId(itemId);
        }}
        spaces={spaces}
        defaultSpaceId={view.kind === 'space' ? view.spaceId : null}
        editingItem={editingItem}
      />
    </div>
  );
}
