import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { ChevronDown, ChevronRight, Folder, FolderTree, Loader2, MoreHorizontal } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { FileBrowserSkeleton } from '@/components/Skeleton';
import {
  useCorpusDirectoryQuery,
  type CorpusEntryDto,
  type CorpusSourceDto,
} from '@/features/corpus';
import type { DocumentMetadata } from '@/types/fileBrowser';
import { formatFileSize } from '@/utils/files';

import { ROW_HEIGHT } from './CorpusRow';
import { ErrorState } from './EmptyStates';
import { FileIcon } from './FileIcon';

interface CorpusTreeViewProps {
  source: CorpusSourceDto;
  onEntryOpen: (_entry: CorpusEntryDto) => void;
  onEntryContextMenu: (_event: React.MouseEvent, _entry: CorpusEntryDto) => void;
  onOpenInExplorer?: (_rootPath: string, _entryPath?: string) => void;
}

const FOLDER_ROW_HEIGHT = 34;
const INDENT_PX = 14;

interface DirectoryState {
  entries: CorpusEntryDto[];
  isLoading: boolean;
  isFetching: boolean;
  isRefetching: boolean;
  error: string | null;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  isFetchNextPageError: boolean;
  fetchNextPage: () => void;
  refetch: () => void;
}

type CorpusTreeRow =
  | { key: string; kind: 'dir'; entry: CorpusEntryDto; depth: number; expanded: boolean }
  | { key: string; kind: 'file'; entry: CorpusEntryDto; depth: number }
  | { key: string; kind: 'loading'; parentPath: string; depth: number }
  | {
      key: string;
      kind: 'error';
      parentPath: string;
      message: string;
      depth: number;
      isRetrying: boolean;
      onRetry: () => void;
    }
  | {
      key: string;
      kind: 'load-more';
      parentPath: string;
      depth: number;
      isFetching: boolean;
      isFetchingNextPage: boolean;
      hasError: boolean;
      onLoadMore: () => void;
    };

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

/**
 * Headless loader mounted only for currently expanded directories so
 * large corpora pay O(expanded directories) instead of loading every node.
 */
function DirectoryLevelLoader({
  sourceId,
  parentPath,
  onUpdate,
}: {
  sourceId: string;
  parentPath: string;
  onUpdate: (_parentPath: string, _state: DirectoryState) => void;
}) {
  const query = useCorpusDirectoryQuery(sourceId, parentPath);
  const {
    data,
    isPending,
    isFetching,
    isRefetching,
    isError,
    error,
    hasNextPage,
    isFetchingNextPage,
    isFetchNextPageError,
    fetchNextPage,
    refetch,
  } = query;

  const entries = useMemo(
    () => data?.pages.flatMap((page) => page.entries) ?? [],
    [data],
  );

  useEffect(() => {
    onUpdate(parentPath, {
      entries,
      isLoading: isPending,
      isFetching,
      isRefetching,
      error: isError ? (error instanceof Error ? error.message : 'Failed to load directory') : null,
      hasNextPage: Boolean(hasNextPage),
      isFetchingNextPage,
      isFetchNextPageError,
      fetchNextPage: () => {
        if (isFetching) return;
        void fetchNextPage({ cancelRefetch: false });
      },
      refetch: () => {
        if (isFetching) return;
        void refetch();
      },
    });
  }, [
    entries,
    error,
    fetchNextPage,
    hasNextPage,
    isError,
    isFetchNextPageError,
    isFetching,
    isFetchingNextPage,
    isPending,
    isRefetching,
    onUpdate,
    parentPath,
    refetch,
  ]);

  return null;
}

function flattenDirectory(
  parentPath: string,
  depth: number,
  expanded: Set<string>,
  dirStates: Map<string, DirectoryState>,
  rows: CorpusTreeRow[],
): void {
  const state = dirStates.get(parentPath);
  if (!state) {
    if (parentPath !== '') {
      rows.push({ key: `loading:${parentPath}`, kind: 'loading', parentPath, depth });
    }
    return;
  }

  if (state.isLoading && state.entries.length === 0) {
    rows.push({ key: `loading:${parentPath}`, kind: 'loading', parentPath, depth });
    return;
  }

  if (state.error && state.entries.length === 0) {
    rows.push({
      key: `error:${parentPath}`,
      kind: 'error',
      parentPath,
      message: state.error,
      depth,
      isRetrying: state.isRefetching,
      onRetry: state.refetch,
    });
    return;
  }

  if (parentPath !== '' && state.error && !state.isFetchNextPageError) {
    rows.push({
      key: `refresh-error:${parentPath}`,
      kind: 'error',
      parentPath,
      message: state.error,
      depth,
      isRetrying: state.isRefetching,
      onRetry: state.refetch,
    });
  }

  for (const entry of state.entries) {
    if (entry.kind === 'directory') {
      const isExpanded = expanded.has(entry.path);
      rows.push({ key: `dir:${entry.path}`, kind: 'dir', entry, depth, expanded: isExpanded });
      if (isExpanded) {
        flattenDirectory(entry.path, depth + 1, expanded, dirStates, rows);
      }
    } else {
      rows.push({ key: `file:${entry.path}`, kind: 'file', entry, depth });
    }
  }

  if (state.hasNextPage || state.isFetchNextPageError) {
    rows.push({
      key: `load-more:${parentPath}`,
      kind: 'load-more',
      parentPath,
      depth,
      isFetching: state.isFetching,
      isFetchingNextPage: state.isFetchingNextPage,
      hasError: state.isFetchNextPageError,
      onLoadMore: state.fetchNextPage,
    });
  }
}

/**
 * Lazy-loading virtualized directory tree for a `CorpusSource`.
 * Expands directories on demand with cursor continuation per directory.
 */
export function CorpusTreeView({
  source,
  onEntryOpen,
  onEntryContextMenu,
  onOpenInExplorer,
}: CorpusTreeViewProps) {
  const parentRef = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [dirStates, setDirStates] = useState<Map<string, DirectoryState>>(() => new Map());

  // Reset expansion state when switching to a different corpus source.
  useEffect(() => {
    setExpanded(new Set());
    setDirStates(new Map());
  }, [source.id]);

  const rootQuery = useCorpusDirectoryQuery(source.id, '');
  const {
    data: rootData,
    isPending: rootIsPending,
    isFetching: rootIsFetching,
    isRefetching: rootIsRefetching,
    isError: rootIsError,
    error: rootError,
    hasNextPage: rootHasNextPage,
    isFetchingNextPage: rootIsFetchingNextPage,
    isFetchNextPageError: rootIsFetchNextPageError,
    fetchNextPage: rootFetchNextPage,
    refetch: rootRefetch,
  } = rootQuery;
  const rootEntries = useMemo(
    () => rootData?.pages.flatMap((page) => page.entries) ?? [],
    [rootData],
  );

  const handleDirUpdate = useCallback((parentPath: string, state: DirectoryState) => {
    setDirStates((previous) => {
      const next = new Map(previous);
      next.set(parentPath, state);
      return next;
    });
  }, []);

  const toggleDirectory = useCallback((path: string) => {
    setExpanded((previous) => {
      const next = new Set(previous);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  }, []);

  const combinedDirStates = useMemo(() => {
    const next = new Map(dirStates);
    next.set('', {
      entries: rootEntries,
      isLoading: rootIsPending,
      isFetching: rootIsFetching,
      isRefetching: rootIsRefetching,
      error: rootIsError
        ? rootError instanceof Error
          ? rootError.message
          : 'Failed to load directory'
        : null,
      hasNextPage: Boolean(rootHasNextPage),
      isFetchingNextPage: rootIsFetchingNextPage,
      isFetchNextPageError: rootIsFetchNextPageError,
      fetchNextPage: () => {
        if (rootIsFetching) return;
        void rootFetchNextPage({ cancelRefetch: false });
      },
      refetch: () => {
        if (rootIsFetching) return;
        void rootRefetch();
      },
    });
    return next;
  }, [
    dirStates,
    rootEntries,
    rootError,
    rootFetchNextPage,
    rootHasNextPage,
    rootIsError,
    rootIsFetchNextPageError,
    rootIsFetching,
    rootIsFetchingNextPage,
    rootIsPending,
    rootIsRefetching,
    rootRefetch,
  ]);

  const rows = useMemo(() => {
    const result: CorpusTreeRow[] = [];
    flattenDirectory('', 0, expanded, combinedDirStates, result);
    return result;
  }, [combinedDirStates, expanded]);

  const getItemKey = useCallback((index: number) => rows[index]?.key ?? index, [rows]);
  const estimateSize = useCallback(
    (index: number) => (rows[index]?.kind === 'file' ? ROW_HEIGHT : FOLDER_ROW_HEIGHT),
    [rows],
  );

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    getItemKey,
    estimateSize,
    overscan: 10,
  });

  const expandedList = useMemo(() => Array.from(expanded), [expanded]);
  const [retryingRoot, setRetryingRoot] = useState<{
    sourceId: string;
    message: string;
  } | null>(null);

  const handleRetryRoot = () => {
    if (rootQuery.isFetching) return;
    const message = rootQuery.error instanceof Error ? rootQuery.error.message : 'Failed to load entries.';
    setRetryingRoot({ sourceId: source.id, message });
    void rootRefetch().finally(() => {
      setRetryingRoot((current) => (current?.sourceId === source.id ? null : current));
    });
  };

  if (rootQuery.isPending) {
    const activeRetryMessage = retryingRoot?.sourceId === source.id ? retryingRoot.message : null;
    if (activeRetryMessage !== null) {
      return (
        <ErrorState
          message={activeRetryMessage}
          onRetry={handleRetryRoot}
          isRetrying
        />
      );
    }
    return <FileBrowserSkeleton view="list" count={10} />;
  }

  if (rootQuery.isError && rootEntries.length === 0) {
    const message = rootQuery.error instanceof Error ? rootQuery.error.message : 'Failed to load entries.';
    return (
      <ErrorState
        message={message}
        onRetry={handleRetryRoot}
        isRetrying={rootIsRefetching}
      />
    );
  }

  const rootRefreshErrorMessage =
    rootQuery.isError && !rootIsFetchNextPageError && rootEntries.length > 0
      ? rootQuery.error instanceof Error
        ? rootQuery.error.message
        : 'Could not refresh directory.'
      : null;

  if (rootEntries.length === 0) {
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
    <>
      {expandedList.map((dirPath) => (
        <DirectoryLevelLoader
          key={dirPath}
          sourceId={source.id}
          parentPath={dirPath}
          onUpdate={handleDirUpdate}
        />
      ))}

      <div
        ref={parentRef}
        className="min-h-0 max-h-full overflow-y-auto rounded-xl border border-border-subtle bg-surface"
      >
        {rootRefreshErrorMessage ? (
          <div
            role="alert"
            className="flex items-center justify-between gap-2 border-b border-border-subtle bg-danger-muted/50 px-3.5 py-2 text-xs text-danger-fg"
          >
            <span>{rootRefreshErrorMessage}</span>
            <button
              type="button"
              disabled={rootIsFetching}
              onClick={() => {
                if (rootIsFetching) return;
                void rootRefetch();
              }}
              className="shrink-0 font-medium underline underline-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {rootIsRefetching ? 'Retrying…' : 'Retry'}
            </button>
          </div>
        ) : null}
        <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative' }}>
          {virtualizer.getVirtualItems().map((virtualRow) => {
            const row = rows[virtualRow.index];
            if (!row) return null;
            const isLast = virtualRow.index === rows.length - 1;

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
                {row.kind === 'dir' ? (
                  <button
                    type="button"
                    onClick={() => toggleDirectory(row.entry.path)}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      onEntryContextMenu(event, row.entry);
                    }}
                    aria-expanded={row.expanded}
                    className="row-hover flex w-full items-center gap-2 bg-surface-sunken/35 pr-3.5 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                    style={{
                      height: FOLDER_ROW_HEIGHT,
                      paddingLeft: 12 + row.depth * INDENT_PX,
                    }}
                  >
                    {row.expanded ? (
                      <ChevronDown className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} />
                    ) : (
                      <ChevronRight className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} />
                    )}
                    <Folder className="h-4 w-4 shrink-0 text-accent/80" strokeWidth={1.75} />
                    <span className="truncate font-sans text-ui font-semibold tracking-[-0.01em] text-text-primary">
                      {row.entry.name}
                    </span>
                    {row.entry.childCount != null ? (
                      <span className="shrink-0 text-xs tabular-nums text-text-muted">
                        {row.entry.childCount.toLocaleString()}
                      </span>
                    ) : null}
                  </button>
                ) : row.kind === 'file' ? (
                  <div
                    role="button"
                    tabIndex={0}
                    onClick={() => onEntryOpen(row.entry)}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      onEntryContextMenu(event, row.entry);
                    }}
                    onKeyDown={(event) => {
                      if (event.target !== event.currentTarget) return;
                      if (event.key === 'Enter' || event.key === ' ') {
                        event.preventDefault();
                        onEntryOpen(row.entry);
                      }
                    }}
                    style={{ height: ROW_HEIGHT, paddingLeft: 12 + row.depth * INDENT_PX }}
                    className="row-hover group flex cursor-pointer items-center gap-3 pr-3.5 transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                  >
                    <FileIcon file={entryToIconFile(row.entry)} size={16} className="shrink-0" />
                    <div className="flex min-w-0 flex-1 flex-col">
                      <span className="truncate font-sans text-ui font-semibold tracking-[-0.01em] text-text-primary">
                        {row.entry.name}
                      </span>
                      <span className="truncate text-xs tabular-nums text-text-muted">
                        {[
                          row.entry.sizeBytes != null && row.entry.sizeBytes > 0
                            ? formatFileSize(row.entry.sizeBytes)
                            : null,
                          row.entry.language,
                        ]
                          .filter(Boolean)
                          .join(' · ') || row.entry.path}
                      </span>
                    </div>

                    {canOpenInExplorer ? (
                      <button
                        type="button"
                        aria-label={`Open ${row.entry.name} in Explorer`}
                        title="Open in Explorer"
                        onClick={(event) => {
                          event.stopPropagation();
                          if (source.rootPath) {
                            onOpenInExplorer?.(source.rootPath, row.entry.path);
                          }
                        }}
                        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted opacity-0 transition-[opacity,background-color,color] duration-fast hover:bg-surface-raised hover:text-text-primary group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <FolderTree className="h-3.5 w-3.5" strokeWidth={1.75} />
                      </button>
                    ) : null}

                    <button
                      type="button"
                      aria-label={`Actions for ${row.entry.name}`}
                      onClick={(event) => {
                        event.stopPropagation();
                        onEntryContextMenu(event, row.entry);
                      }}
                      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted opacity-60 transition-[opacity,background-color,color] duration-fast hover:bg-surface-raised hover:text-text-primary group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <MoreHorizontal className="h-4 w-4" />
                    </button>
                  </div>
                ) : row.kind === 'loading' ? (
                  <div
                    className="flex items-center gap-2 text-xs text-text-muted"
                    style={{ height: FOLDER_ROW_HEIGHT, paddingLeft: 16 + row.depth * INDENT_PX }}
                  >
                    <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                    <span>Loading…</span>
                  </div>
                ) : row.kind === 'error' ? (
                  <div
                    role="alert"
                    className="flex items-center gap-2 text-xs text-danger-fg"
                    style={{ height: FOLDER_ROW_HEIGHT, paddingLeft: 16 + row.depth * INDENT_PX }}
                  >
                    <span className="truncate">{row.message}</span>
                    <button
                      type="button"
                      disabled={row.isRetrying}
                      onClick={row.onRetry}
                      className="shrink-0 font-medium underline underline-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      {row.isRetrying ? 'Retrying…' : 'Retry'}
                    </button>
                  </div>
                ) : row.hasError && !row.isFetchingNextPage ? (
                  <div
                    role="alert"
                    className="flex items-center gap-2 text-xs text-text-muted"
                    style={{ height: FOLDER_ROW_HEIGHT, paddingLeft: 16 + row.depth * INDENT_PX }}
                  >
                    <span>Could not load more items.</span>
                    <button
                      type="button"
                      disabled={row.isFetching}
                      onClick={row.onLoadMore}
                      className="font-medium text-accent underline underline-offset-2 hover:text-accent/80 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      Retry
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    disabled={row.isFetching}
                    onClick={row.onLoadMore}
                    className="row-hover flex w-full items-center gap-2 text-left text-xs font-medium text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:opacity-60"
                    style={{ height: FOLDER_ROW_HEIGHT, paddingLeft: 16 + row.depth * INDENT_PX }}
                  >
                    {row.isFetchingNextPage ? (
                      <>
                        <Loader2 className="h-3 w-3 animate-spin" aria-hidden="true" />
                        <span>Loading more…</span>
                      </>
                    ) : (
                      <span>Load more…</span>
                    )}
                  </button>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </>
  );
}
