import { useEffect, useMemo, useRef, useState } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { FolderTree, Loader2, MoreHorizontal } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { FileBrowserSkeleton } from '@/components/Skeleton';
import {
  useCorpusEntriesInfiniteQuery,
  type CorpusEntryDto,
  type CorpusSourceDto,
} from '@/features/corpus';
import type { DocumentMetadata } from '@/types/fileBrowser';
import { formatFileSize } from '@/utils/files';

import { ROW_HEIGHT } from './CorpusRow';
import { ErrorState } from './EmptyStates';
import { FileIcon } from './FileIcon';

interface CorpusListViewProps {
  source: CorpusSourceDto;
  onEntryOpen: (_entry: CorpusEntryDto) => void;
  onEntryContextMenu: (_event: React.MouseEvent, _entry: CorpusEntryDto) => void;
  onOpenInExplorer?: (_rootPath: string, _entryPath?: string) => void;
}

const PREFETCH_THRESHOLD = 25;

function entryToIconFile(entry: CorpusEntryDto): DocumentMetadata {
  return {
    id: entry.path,
    fileName: entry.name,
    filePath: entry.path,
    fileType: entry.extension ?? '',
    category: 'document',
    wordCount: 0,
    modifiedAt: entry.modifiedAt ?? '',
    indexedAt: '',
    web: false,
    typeBucket: entry.language ?? '',
  } as DocumentMetadata;
}

function formatEntryMeta(entry: CorpusEntryDto): string {
  const parts: string[] = [];
  const lastSlash = entry.path.lastIndexOf('/');
  if (lastSlash > 0) {
    parts.push(entry.path.slice(0, lastSlash));
  }
  if (entry.sizeBytes != null && entry.sizeBytes > 0) {
    parts.push(formatFileSize(entry.sizeBytes));
  }
  if (entry.modifiedAt) {
    const parsed = Date.parse(entry.modifiedAt);
    if (!Number.isNaN(parsed)) {
      parts.push(new Date(parsed).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' }));
    }
  }
  return parts.join(' · ');
}

/**
 * Infinite-cursor virtualized flat list for a `CorpusSource`.
 * Streams arbitrarily large corpora without truncation caps.
 */
export function CorpusListView({
  source,
  onEntryOpen,
  onEntryContextMenu,
  onOpenInExplorer,
}: CorpusListViewProps) {
  const parentRef = useRef<HTMLDivElement>(null);
  const [retryingInitial, setRetryingInitial] = useState<{
    sourceId: string;
    message: string;
  } | null>(null);

  const query = useCorpusEntriesInfiniteQuery(source.id, {
    mode: 'flat',
  });
  const { hasNextPage, isFetching, isFetchingNextPage, isFetchNextPageError, fetchNextPage } =
    query;

  const entries = useMemo(
    () => query.data?.pages.flatMap((page) => page.entries) ?? [],
    [query.data],
  );

  const showFooterRow = hasNextPage || isFetchNextPageError;
  const rowCount = entries.length + (showFooterRow ? 1 : 0);

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => parentRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
  });

  const virtualItems = virtualizer.getVirtualItems();
  const lastVisibleIndex = virtualItems[virtualItems.length - 1]?.index ?? -1;

  useEffect(() => {
    if (
      hasNextPage &&
      !isFetching &&
      !isFetchingNextPage &&
      !isFetchNextPageError &&
      entries.length > 0 &&
      lastVisibleIndex >= 0 &&
      lastVisibleIndex >= entries.length - PREFETCH_THRESHOLD
    ) {
      void fetchNextPage({ cancelRefetch: false });
    }
  }, [
    entries.length,
    fetchNextPage,
    hasNextPage,
    isFetchNextPageError,
    isFetching,
    isFetchingNextPage,
    lastVisibleIndex,
  ]);

  const handleRetryInitial = () => {
    if (query.isFetching) return;
    const message = query.error instanceof Error ? query.error.message : 'Failed to load entries.';
    setRetryingInitial({ sourceId: source.id, message });
    void query.refetch().finally(() => {
      setRetryingInitial((current) => (current?.sourceId === source.id ? null : current));
    });
  };

  if (query.isPending) {
    const activeRetryMessage =
      retryingInitial?.sourceId === source.id ? retryingInitial.message : null;
    if (activeRetryMessage !== null) {
      return (
        <ErrorState
          message={activeRetryMessage}
          onRetry={handleRetryInitial}
          isRetrying
        />
      );
    }
    return <FileBrowserSkeleton view="list" count={10} />;
  }

  if (query.isError && entries.length === 0) {
    const message = query.error instanceof Error ? query.error.message : 'Failed to load entries.';
    return (
      <ErrorState
        message={message}
        onRetry={handleRetryInitial}
        isRetrying={query.isRefetching}
      />
    );
  }

  const refreshErrorMessage =
    query.isError && !isFetchNextPageError && entries.length > 0
      ? query.error instanceof Error
        ? query.error.message
        : 'Could not refresh files.'
      : null;

  if (entries.length === 0) {
    return (
      <div className="rounded-xl border border-border-subtle bg-surface p-6">
        <EmptyState
          title="No indexed files yet."
          description="Files from this workspace will appear here once indexed."
          action={
            source.capabilities.openInExplorer && source.rootPath && onOpenInExplorer
              ? {
                  label: 'Open in Explorer',
                  onClick: () => onOpenInExplorer(source.rootPath!),
                }
              : undefined
          }
        />
      </div>
    );
  }

  const canOpenInExplorer = Boolean(
    source.capabilities.openInExplorer && source.rootPath && onOpenInExplorer,
  );

  return (
    <div
      ref={parentRef}
      className="min-h-0 max-h-full overflow-y-auto rounded-xl border border-border-subtle bg-surface"
    >
      {refreshErrorMessage ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 border-b border-border-subtle bg-danger-muted/50 px-3.5 py-2 text-xs text-danger-fg"
        >
          <span>{refreshErrorMessage}</span>
          <button
            type="button"
            disabled={isFetching}
            onClick={() => {
              if (isFetching) return;
              void query.refetch();
            }}
            className="shrink-0 font-medium underline underline-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {query.isRefetching ? 'Retrying…' : 'Retry'}
          </button>
        </div>
      ) : null}
      <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative' }}>
        {virtualItems.map((virtualRow) => {
          const isLoaderRow = virtualRow.index >= entries.length;
          const entry = entries[virtualRow.index];
          const isLast = virtualRow.index === rowCount - 1;

          return (
            <div
              key={virtualRow.key}
              className={!isLast ? 'border-b border-border-subtle' : undefined}
              style={{
                position: 'absolute',
                top: 0,
                left: 0,
                width: '100%',
                transform: `translateY(${virtualRow.start}px)`,
              }}
            >
              {isLoaderRow ? (
                <div
                  className="flex items-center justify-center gap-2 text-xs text-text-muted"
                  style={{ height: ROW_HEIGHT }}
                >
                  {isFetchNextPageError && !isFetchingNextPage ? (
                    <>
                      <span>Could not load more files.</span>
                      <button
                        type="button"
                        disabled={isFetching}
                        onClick={() => {
                          if (isFetching) return;
                          void fetchNextPage({ cancelRefetch: false });
                        }}
                        className="font-medium text-accent underline underline-offset-2 hover:text-accent/80 disabled:cursor-not-allowed disabled:opacity-50"
                      >
                        Retry
                      </button>
                    </>
                  ) : (
                    <>
                      <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                      <span>Loading more files…</span>
                    </>
                  )}
                </div>
              ) : entry ? (
                <div
                  role="button"
                  tabIndex={0}
                  onClick={() => onEntryOpen(entry)}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    onEntryContextMenu(event, entry);
                  }}
                  onKeyDown={(event) => {
                    if (event.target !== event.currentTarget) return;
                    if (event.key === 'Enter' || event.key === ' ') {
                      event.preventDefault();
                      onEntryOpen(entry);
                    }
                  }}
                  style={{ height: ROW_HEIGHT }}
                  className="row-hover group flex cursor-pointer items-center gap-3 px-3.5 transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                >
                  <FileIcon file={entryToIconFile(entry)} size={16} className="shrink-0" />

                  <div className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate font-sans text-ui font-semibold tracking-[-0.01em] text-text-primary">
                      {entry.name}
                    </span>
                    <span className="truncate text-xs tabular-nums text-text-muted" title={entry.path}>
                      {formatEntryMeta(entry) || entry.path}
                    </span>
                  </div>

                  {entry.language || entry.extension ? (
                    <span
                      aria-hidden="true"
                      className="hidden h-6 shrink-0 items-center rounded-full border border-border-subtle bg-surface-sunken px-2.5 text-[11px] font-medium text-text-secondary sm:inline-flex"
                    >
                      {entry.language || entry.extension?.toUpperCase()}
                    </span>
                  ) : null}

                  {canOpenInExplorer ? (
                    <button
                      type="button"
                      aria-label={`Open ${entry.name} in Explorer`}
                      title="Open in Explorer"
                      onClick={(event) => {
                        event.stopPropagation();
                        if (source.rootPath) {
                          onOpenInExplorer?.(source.rootPath, entry.path);
                        }
                      }}
                      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted opacity-0 transition-[opacity,background-color,color] duration-fast hover:bg-surface-raised hover:text-text-primary group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <FolderTree className="h-3.5 w-3.5" strokeWidth={1.75} />
                    </button>
                  ) : null}

                  <button
                    type="button"
                    aria-label={`Actions for ${entry.name}`}
                    onClick={(event) => {
                      event.stopPropagation();
                      onEntryContextMenu(event, entry);
                    }}
                    className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted opacity-60 transition-[opacity,background-color,color] duration-fast hover:bg-surface-raised hover:text-text-primary group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <MoreHorizontal className="h-4 w-4" />
                  </button>
                </div>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}
