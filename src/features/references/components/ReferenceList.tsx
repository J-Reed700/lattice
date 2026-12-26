import { useMemo, useRef, type ReactNode } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import {
  differenceInCalendarDays,
  format,
  isSameMonth,
  isToday,
  isYesterday,
  startOfMonth,
} from 'date-fns';
import { Loader2, PanelLeft } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { SidebarHeader, SidebarSearch, SidebarTabs } from '@/components/ui/SidebarHeader';
import { PassageListItem } from '@/features/references/components/PassageListItem';
import { ReferenceListItem } from '@/features/references/components/ReferenceListItem';
import { ReferenceOriginPicker } from '@/features/references/components/ReferenceOriginPicker';
import type {
  OriginFilter,
  StatusChip,
  UseReferenceInboxResult,
} from '@/features/references/hooks/useReferenceInbox';
import type { InboxItem } from '@/features/references/model/inboxItems';
import type { ConversationMessageBookmarkDto } from '@/types';
import type { PassageReferenceDto } from '@/types/api/references';
import { chatReferenceKey } from '@/utils/chatReferenceIndex';
import { createObserveElementRect } from '@/utils/virtualizerRect';


interface ReferenceListProps {
  state: UseReferenceInboxResult;
  onToggleCollapse: () => void;
  onOpenInOrigin: (bookmark: ConversationMessageBookmarkDto) => void;
  onCopy: (bookmark: ConversationMessageBookmarkDto) => void;
  onDelete: (bookmark: ConversationMessageBookmarkDto) => void;
  onOpenPassageSource: (passage: PassageReferenceDto) => void;
  onCopyPassage: (passage: PassageReferenceDto) => void;
  onDeletePassage: (passage: PassageReferenceDto) => void;
}

function LoadFailure({ message, onRetry, isRetrying }: { message: string; onRetry: () => void; isRetrying: boolean }) {
  return (
    <p className="px-4 py-6 text-sm text-text-secondary">
      {message}{' '}
      <button
        type="button"
        onClick={onRetry}
        disabled={isRetrying}
        className="text-accent underline-offset-2 hover:underline disabled:opacity-60"
      >
        Retry
      </button>
    </p>
  );
}

type GroupKey = 'today' | 'yesterday' | 'thisWeek' | 'thisMonth' | string;

interface Group {
  key: GroupKey;
  label: string;
  items: InboxItem[];
}

function groupByDate(items: InboxItem[]): Group[] {
  const now = new Date();
  const groups = new Map<GroupKey, Group>();

  const push = (key: GroupKey, label: string, item: InboxItem) => {
    let group = groups.get(key);
    if (!group) {
      group = { key, label, items: [] };
      groups.set(key, group);
    }
    group.items.push(item);
  };

  for (const item of items) {
    const date = new Date(item.createdAt);
    if (Number.isNaN(date.getTime())) {
      push('unknown', 'Earlier', item);
      continue;
    }
    if (isToday(date)) push('today', 'Today', item);
    else if (isYesterday(date)) push('yesterday', 'Yesterday', item);
    else if (differenceInCalendarDays(now, date) < 7) push('thisWeek', 'This week', item);
    else if (isSameMonth(date, now)) push('thisMonth', 'This month', item);
    else {
      const monthStart = startOfMonth(date);
      const key = format(monthStart, 'yyyy-MM');
      const label = format(monthStart, 'MMM yyyy');
      push(key, label, item);
    }
  }

  const order: GroupKey[] = ['today', 'yesterday', 'thisWeek', 'thisMonth'];
  const fixed: Group[] = [];
  for (const k of order) {
    const group = groups.get(k);
    if (group) fixed.push(group);
  }
  const monthGroups = [...groups.values()]
    .filter((g) => !order.includes(g.key) && g.key !== 'unknown')
    .sort((a, b) => (a.key > b.key ? -1 : 1));
  const unknownGroup = groups.get('unknown');
  return [
    ...fixed,
    ...monthGroups,
    ...(unknownGroup ? [unknownGroup] : []),
  ];
}

type VirtualRow =
  | { kind: 'header'; key: string; label: string; isFirst: boolean }
  | { kind: 'item'; key: string; item: InboxItem };

const HEADER_ESTIMATE = 32;
const ITEM_ESTIMATE = 84;
const INITIAL_REFERENCE_RECT = { width: 280, height: 800 };
const OBSERVE_REFERENCE_RECT = createObserveElementRect(INITIAL_REFERENCE_RECT);

const FILTER_OPTIONS: Array<{ id: StatusChip; label: string }> = [
  { id: 'all', label: 'All' },
  { id: 'recent', label: 'Recent' },
  { id: 'captured', label: 'Captured' },
];

/**
 * Full left-sidebar for the reference inbox: wordmark top rail, origin picker,
 * search, filter chips, grouped reference list, footer.
 * Spec §4.
 */
export function ReferenceList({
  state,
  onToggleCollapse,
  onOpenInOrigin,
  onCopy,
  onDelete,
  onOpenPassageSource,
  onCopyPassage,
  onDeletePassage,
}: ReferenceListProps) {
  const {
    filteredItems,
    journalsById,
    capturedIndex,
    isLoading,
    listLoadFailed,
    isRetryingLoad,
    retryLoad,
    query,
    setQuery,
    originFilter,
    setOriginFilter,
    statusChip,
    setStatusChip,
    selectedId,
    setSelectedId,
  } = state;

  const scrollRef = useRef<HTMLDivElement>(null);
  const groups = useMemo(() => groupByDate(filteredItems), [filteredItems]);
  const rows = useMemo<VirtualRow[]>(() => {
    const flattened: VirtualRow[] = [];
    groups.forEach((group, groupIndex) => {
      flattened.push({ kind: 'header', key: `header:${group.key}`, label: group.label, isFirst: groupIndex === 0 });
      for (const item of group.items) {
        const key = item.kind === 'passage' ? `passage:${item.passage.id}` : `bookmark:${item.bookmark.id}`;
        flattened.push({ kind: 'item', key, item });
      }
    });
    return flattened;
  }, [groups]);

  const estimateRowSize = (index: number) => (
    rows[index]?.kind === 'header' ? HEADER_ESTIMATE : ITEM_ESTIMATE
  );

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: estimateRowSize,
    getItemKey: (index) => rows[index]?.key ?? index,
    measureElement: (element) => {
      const measured = element.getBoundingClientRect().height;
      if (measured > 0) return measured;
      const index = Number(element.getAttribute('data-index') ?? '0');
      return estimateRowSize(Number.isNaN(index) ? 0 : index);
    },
    observeElementRect: OBSERVE_REFERENCE_RECT,
    initialRect: INITIAL_REFERENCE_RECT,
    overscan: 8,
    useAnimationFrameWithResizeObserver: true,
  });

  const isEmpty = !isLoading && filteredItems.length === 0;
  // A list still loading, or one that failed with nothing to show, has no count yet.
  const countKnown = filteredItems.length > 0 || (!isLoading && !listLoadFailed);
  const isFilteredEmpty =
    isEmpty && (query.trim() !== '' || originFilter !== 'all' || statusChip !== 'all');

  const handleOriginChange = (value: OriginFilter) => setOriginFilter(value);

  return (
    <aside className="flex h-full w-[280px] shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70">
      <SidebarHeader
        title="References"
        actions={
          <IconButton label="Hide sidebar" shortcut="⌘\" onClick={onToggleCollapse}>
            <PanelLeft />
          </IconButton>
        }
      />

      <div className="shrink-0 space-y-2 border-b border-border-subtle px-4 pb-2.5 pt-1">
        <ReferenceOriginPicker value={originFilter} onChange={handleOriginChange} />
        <SidebarSearch value={query} onChange={setQuery} placeholder="Search references" />
        <SidebarTabs value={statusChip} onChange={setStatusChip} options={FILTER_OPTIONS} />
      </div>

      {/* List body */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto">
        {isLoading ? (
          <p className="flex items-center gap-2 px-4 py-6 text-sm text-text-muted">
            <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            Loading…
          </p>
        ) : isEmpty && listLoadFailed ? (
          // An empty shelf would read as "you have saved nothing" instead of
          // "we could not look".
          <LoadFailure message="Couldn't load references." onRetry={retryLoad} isRetrying={isRetryingLoad} />
        ) : isEmpty ? (
          <p className="px-4 py-6 text-sm text-text-secondary">
            {isFilteredEmpty ? 'No references match.' : 'No references yet.'}
          </p>
        ) : (
          <div className="py-2">
            {/* One list loaded and the other did not: what is shown is not all that is saved. */}
            {listLoadFailed && (
              <LoadFailure message="Couldn't load all references." onRetry={retryLoad} isRetrying={isRetryingLoad} />
            )}
            <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
              {virtualizer.getVirtualItems().map((virtualRow) => {
                const row = rows[virtualRow.index]!;
                let content: ReactNode;
                if (row.kind === 'header') {
                  content = (
                    <h3
                      className={`px-4 py-1.5 font-sans text-xxs font-semibold tracking-[0.01em] text-text-muted ${
                        row.isFirst ? '' : 'pt-4'
                      }`}
                    >
                      {row.label}
                    </h3>
                  );
                } else if (row.item.kind === 'passage') {
                  const { passage } = row.item;
                  content = (
                    <div className="px-2 pb-1">
                      <PassageListItem
                        passage={passage}
                        isActive={selectedId === passage.id}
                        onSelect={() => setSelectedId(passage.id)}
                        onOpenSource={() => onOpenPassageSource(passage)}
                        onCopy={() => onCopyPassage(passage)}
                        onDelete={() => onDeletePassage(passage)}
                      />
                    </div>
                  );
                } else {
                  const { bookmark } = row.item;
                  const key = chatReferenceKey(bookmark.conversationId, bookmark.messageId);
                  const isCaptured = capturedIndex.has(key);
                  const isJournalOrigin = journalsById.has(bookmark.spaceId);
                  content = (
                    <div className="px-2 pb-1">
                      <ReferenceListItem
                        bookmark={bookmark}
                        isActive={selectedId === bookmark.id}
                        isCaptured={isCaptured}
                        isJournalOrigin={isJournalOrigin}
                        onSelect={() => setSelectedId(bookmark.id)}
                        onOpenInOrigin={() => onOpenInOrigin(bookmark)}
                        onCopy={() => onCopy(bookmark)}
                        onDelete={() => onDelete(bookmark)}
                      />
                    </div>
                  );
                }
                return (
                  <div
                    key={row.key}
                    data-index={virtualRow.index}
                    ref={virtualizer.measureElement}
                    style={{
                      position: 'absolute',
                      top: 0,
                      left: 0,
                      width: '100%',
                      transform: `translateY(${virtualRow.start}px)`,
                    }}
                  >
                    {content}
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>

      {/* Footer */}
      <div className="flex h-8 shrink-0 items-center justify-end border-t border-border-subtle px-4">
        <span className="text-xs text-text-muted">
          {countKnown && `${filteredItems.length} ${filteredItems.length === 1 ? 'reference' : 'references'}`}
        </span>
      </div>
    </aside>
  );
}
