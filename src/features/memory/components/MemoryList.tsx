import { useEffect, useRef } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { CheckCircle2, RotateCcw } from 'lucide-react';

import { Button } from '@/components/ui';
import {
  formatMemoryAudience,
  formatMemoryKind,
  formatMemoryOrigin,
  formatShortDate,
  isPrivateScope,
} from '@/features/memory/model/formatters';
import { MemoryStatusBadges } from '@/features/memory/shared/MemoryStatusBadges';
import { SensitivityBadge } from '@/features/memory/shared/SensitivityBadge';
import type { MemoryCatalogItemDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';

const ESTIMATED_ROW_HEIGHT = 84;
/** Rows drawn past each edge. The next page loads once the last one is drawn. */
const OVERSCAN = 10;

interface MemoryListProps {
  items: MemoryCatalogItemDto[];
  selectedId: string | null;
  checkedIds: ReadonlySet<string>;
  hasMore: boolean;
  isLoadingMore: boolean;
  /** Set when the next page failed. It is then loaded again only on request. */
  loadMoreError: string | null;
  onLoadMore: () => void;
  onOpen: (id: string) => void;
  onToggleChecked: (id: string) => void;
  onQuickAction: (item: MemoryCatalogItemDto, action: 'verify' | 'restore') => void;
  /** Set while a change to a memory is running. */
  actionsDisabled: boolean;
}

/** The memories of one view. Only the rows near the viewport are in the page. */
export function MemoryList({
  items,
  selectedId,
  checkedIds,
  hasMore,
  isLoadingMore,
  loadMoreError,
  onLoadMore,
  onOpen,
  onToggleChecked,
  onQuickAction,
  actionsDisabled,
}: MemoryListProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: items.length,
    getScrollElement: () => scrollRef.current,
    getItemKey: (index) => items[index]?.id ?? index,
    estimateSize: () => ESTIMATED_ROW_HEIGHT,
    gap: 8,
    overscan: OVERSCAN,
  });
  const rows = virtualizer.getVirtualItems();
  const lastDrawn = rows[rows.length - 1]?.index ?? -1;
  const reachedEnd = lastDrawn >= items.length - 1;

  useEffect(() => {
    if (reachedEnd && hasMore && !isLoadingMore && !loadMoreError) onLoadMore();
  }, [reachedEnd, hasMore, isLoadingMore, loadMoreError, onLoadMore]);

  return (
    <div ref={scrollRef} className={cn(
        'min-h-0 flex-1 overflow-y-auto px-6 pt-4',
        // Room for the bulk action bar, which floats over the last rows.
        checkedIds.size > 0 ? 'pb-20' : 'pb-4',
      )}>
      <div className="mx-auto max-w-3xl">
        <ul
          aria-label="Memories"
          className="relative"
          style={{ height: `${virtualizer.getTotalSize()}px` }}
        >
          {rows.map((row) => {
            const item = items[row.index];
            if (!item) return null;
            return (
              <li
                key={row.key}
                ref={virtualizer.measureElement}
                data-index={row.index}
                data-testid="memory-catalog-row"
                aria-posinset={row.index + 1}
                aria-setsize={hasMore ? -1 : items.length}
                className="absolute top-0 left-0 w-full"
                style={{ transform: `translateY(${row.start}px)` }}
              >
                <MemoryRow
                  item={item}
                  isSelected={selectedId === item.id}
                  isChecked={checkedIds.has(item.id)}
                  onOpen={onOpen}
                  onToggleChecked={onToggleChecked}
                  onQuickAction={onQuickAction}
                  actionsDisabled={actionsDisabled}
                />
              </li>
            );
          })}
        </ul>

        {isLoadingMore && (
          <p role="status" className="pt-3 text-center text-xs text-text-muted">
            Loading more…
          </p>
        )}
        {loadMoreError && !isLoadingMore && (
          <div role="alert" className="pt-3 text-center text-xs text-danger-fg">
            Could not load more memories: {loadMoreError}
            <Button size="sm" variant="outline" className="ml-2" onClick={onLoadMore}>
              Try again
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}

interface MemoryRowProps {
  item: MemoryCatalogItemDto;
  isSelected: boolean;
  isChecked: boolean;
  onOpen: (id: string) => void;
  onToggleChecked: (id: string) => void;
  onQuickAction: (item: MemoryCatalogItemDto, action: 'verify' | 'restore') => void;
  actionsDisabled: boolean;
}

function MemoryRow({
  item,
  isSelected,
  isChecked,
  onOpen,
  onToggleChecked,
  onQuickAction,
  actionsDisabled,
}: MemoryRowProps) {
  const isActive = item.state === 'active' && !item.forgotten;
  return (
    <div
      className={cn(
        'group relative rounded-xl border bg-surface p-3.5 transition-colors duration-fast',
        isSelected
          ? 'border-accent/60 ring-1 ring-accent/25'
          : 'border-border-subtle hover:border-border-default',
      )}
    >
      <div className="flex items-start gap-3">
        <input
          type="checkbox"
          aria-label={`Select memory ${item.label}`}
          checked={isChecked}
          onChange={() => onToggleChecked(item.id)}
          className={cn(
            'mt-1 h-3.5 w-3.5 shrink-0 rounded border-border-default accent-accent transition-opacity',
            isChecked ? 'opacity-100' : 'opacity-0 group-hover:opacity-100 focus:opacity-100',
          )}
        />

        <button
          type="button"
          onClick={() => onOpen(item.id)}
          // How the details panel finds this row again to hand focus back.
          data-memory-open={item.id}
          className="min-w-0 flex-1 rounded-md text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span className="flex flex-wrap items-center gap-1.5 text-xxs text-text-muted">
            <span className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 font-medium text-text-secondary">
              {formatMemoryKind(item.kind)}
            </span>
            <span>{formatMemoryAudience(item)}</span>
            {item.spaceSensitivity === 'restricted' && !isPrivateScope(item.scope) && (
              <SensitivityBadge sensitivity="restricted" compact />
            )}
            <MemoryStatusBadges item={item} />
            <span>· {formatMemoryOrigin(item.origin)}</span>
            <span className="tabular-nums">· {formatShortDate(item.learnedAt)}</span>
            {item.verifiedAt && <span className="text-[hsl(var(--success-fg))]">· Checked</span>}
            {item.forgotten && <span className="text-text-tertiary">· Forgotten</span>}
          </span>
          <span className="mt-1.5 block text-sm font-medium leading-snug break-words text-text-primary">
            {item.label}
          </span>
        </button>

        <div className="flex shrink-0 items-center gap-1 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
          {isActive && !item.verifiedAt && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs"
              disabled={actionsDisabled}
              onClick={() => onQuickAction(item, 'verify')}
            >
              <CheckCircle2 className="mr-1 h-3.5 w-3.5" />
              Check
            </Button>
          )}
          {item.forgotten && !item.supersededBy && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs"
              disabled={actionsDisabled}
              onClick={() => onQuickAction(item, 'restore')}
            >
              <RotateCcw className="mr-1 h-3.5 w-3.5" />
              Restore
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
