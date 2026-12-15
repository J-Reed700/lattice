import { useMemo, useState } from 'react';

import { FolderTree, Loader2 } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { FileBrowserSkeleton } from '@/components/Skeleton';
import {
  useCorpusSearchQuery,
  type CorpusEntryDto,
  type CorpusSearchHitDto,
  type CorpusSearchMatchKind,
  type CorpusSourceDto,
} from '@/features/corpus';

import { ErrorState } from './EmptyStates';

interface CorpusSearchViewProps {
  source: CorpusSourceDto;
  searchQuery: string;
  onHitOpen: (_entry: CorpusEntryDto, _hit: CorpusSearchHitDto) => void;
  onOpenInExplorer?: (_rootPath: string, _entryPath?: string, _line?: number | null) => void;
}

const MATCH_KIND_LABELS: Record<CorpusSearchMatchKind, string> = {
  hybrid: 'Semantic',
  lexical: 'Text',
  path: 'Path',
};

function formatLineRange(startLine: number | null, endLine: number | null): string | null {
  if (startLine == null) return null;
  if (endLine != null && endLine !== startLine) {
    return `L${startLine}–L${endLine}`;
  }
  return `L${startLine}`;
}

function isSearchSessionExpiredError(error: unknown): boolean {
  const message =
    error instanceof Error ? error.message : typeof error === 'string' ? error : '';
  return /search session expired/i.test(message);
}

function hitToEntry(hit: CorpusSearchHitDto): CorpusEntryDto {
  const dot = hit.name.lastIndexOf('.');
  const extension = dot > 0 ? hit.name.slice(dot + 1).toLowerCase() : null;
  return {
    sourceId: hit.sourceId,
    path: hit.path,
    name: hit.name,
    kind: 'file',
    sizeBytes: null,
    modifiedAt: null,
    language: hit.language,
    extension,
    childCount: null,
    embedded: null,
  };
}

/**
 * Isolated per-source search view for a `CorpusSource`.
 * Displays path, line range, snippet, Reader preview on click, and
 * capability-gated "Open in Explorer at line" action.
 */
export function CorpusSearchView({
  source,
  searchQuery,
  onHitOpen,
  onOpenInExplorer,
}: CorpusSearchViewProps) {
  const query = useCorpusSearchQuery(source.id, searchQuery, {
    enabled: source.capabilities.searchable,
  });
  const [retryingInitial, setRetryingInitial] = useState<{
    key: string;
    message: string;
  } | null>(null);
  const retryKey = `${source.id}\0${query.debouncedQuery}`;

  const hits = useMemo(
    () => query.data?.pages.flatMap((page) => page.hits) ?? [],
    [query.data],
  );

  const isTruncated = useMemo(
    () => query.data?.pages.some((page) => page.truncated) ?? false,
    [query.data],
  );

  const handleRetryInitial = () => {
    if (query.isFetching) return;
    const message = query.error instanceof Error ? query.error.message : 'Search failed.';
    setRetryingInitial({ key: retryKey, message });
    void query.refetch().finally(() => {
      setRetryingInitial((current) => (current?.key === retryKey ? null : current));
    });
  };

  if (query.isDebouncing || (query.isPending && query.debouncedQuery.length > 0)) {
    const activeRetryMessage =
      !query.isDebouncing && retryingInitial?.key === retryKey ? retryingInitial.message : null;
    if (activeRetryMessage !== null) {
      return (
        <ErrorState
          message={activeRetryMessage}
          onRetry={handleRetryInitial}
          isRetrying
        />
      );
    }
    return <FileBrowserSkeleton view="list" count={6} />;
  }

  if (query.isError && hits.length === 0) {
    const message = query.error instanceof Error ? query.error.message : 'Search failed.';
    return (
      <ErrorState
        message={message}
        onRetry={handleRetryInitial}
        isRetrying={query.isRefetching}
      />
    );
  }

  const refreshErrorMessage =
    query.isError && !query.isFetchNextPageError && hits.length > 0
      ? query.error instanceof Error
        ? query.error.message
        : 'Could not refresh search results.'
      : null;

  if (hits.length === 0) {
    return (
      <div className="rounded-xl border border-border-subtle bg-surface p-6">
        <EmptyState
          title="No matches found."
          description={`Nothing in ${source.name} matched “${searchQuery.trim()}”.`}
        />
      </div>
    );
  }

  const canOpenInExplorer = Boolean(
    source.capabilities.openInExplorer && source.rootPath && onOpenInExplorer,
  );

  return (
    <div className="min-h-0 max-h-full overflow-y-auto rounded-xl border border-border-subtle bg-surface">
      {refreshErrorMessage ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-2 border-b border-border-subtle bg-danger-muted/50 px-4 py-2 text-xs text-danger-fg"
        >
          <span>{refreshErrorMessage}</span>
          <button
            type="button"
            disabled={query.isFetching}
            onClick={() => {
              if (query.isFetching) return;
              void query.refetch();
            }}
            className="shrink-0 font-medium underline underline-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {query.isRefetching ? 'Retrying…' : 'Retry'}
          </button>
        </div>
      ) : null}
      <ul className="divide-y divide-border-subtle">
        {hits.map((hit, index) => {
          const lineRange = formatLineRange(hit.startLine, hit.endLine);
          const entry = hitToEntry(hit);
          return (
            <li key={`${hit.path}:${hit.startLine ?? 'p'}:${index}`}>
              <div
                role="button"
                tabIndex={0}
                onClick={() => onHitOpen(entry, hit)}
                onKeyDown={(event) => {
                  if (event.target !== event.currentTarget) return;
                  if (event.key === 'Enter' || event.key === ' ') {
                    event.preventDefault();
                    onHitOpen(entry, hit);
                  }
                }}
                className="row-hover group flex cursor-pointer items-start gap-3 px-4 py-3 transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                    <span className="truncate font-sans text-ui font-semibold tracking-[-0.01em] text-text-primary">
                      {hit.name}
                    </span>
                    <span className="truncate text-xs text-text-muted" title={hit.path}>
                      {hit.path}
                    </span>
                    {lineRange ? (
                      <span className="shrink-0 font-mono text-[11px] tabular-nums text-text-secondary">
                        {lineRange}
                      </span>
                    ) : null}
                    <span className="shrink-0 rounded-full border border-border-subtle bg-surface-sunken px-2 py-0.5 text-[10.5px] font-medium text-text-muted">
                      {MATCH_KIND_LABELS[hit.matchKind]}
                    </span>
                  </div>
                  {hit.snippet ? (
                    <p className="mt-1 line-clamp-2 font-mono text-xs leading-relaxed text-text-secondary">
                      {hit.snippet}
                    </p>
                  ) : null}
                </div>

                {canOpenInExplorer ? (
                  <button
                    type="button"
                    onClick={(event) => {
                      event.stopPropagation();
                      if (source.rootPath) {
                        onOpenInExplorer?.(source.rootPath, hit.path, hit.startLine);
                      }
                    }}
                    aria-label={
                      lineRange
                        ? `Open ${hit.name} in Explorer at ${lineRange}`
                        : `Open ${hit.name} in Explorer`
                    }
                    className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-border-default bg-surface px-2.5 text-xs font-medium text-text-secondary opacity-85 transition-[opacity,background-color,color] duration-fast hover:bg-surface-raised hover:text-text-primary group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <FolderTree className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
                    <span>{lineRange ? `Explorer ${lineRange}` : 'Explorer'}</span>
                  </button>
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>

      {query.isFetchNextPageError && !query.isFetchingNextPage ? (
        isSearchSessionExpiredError(query.error) ? (
          <div
            role="alert"
            className="flex items-center justify-center gap-2 border-t border-border-subtle p-2.5 text-xs text-text-muted"
          >
            <span>Search session expired.</span>
            <button
              type="button"
              disabled={query.isFetching}
              onClick={() => {
                if (query.isFetching) return;
                void query.refetch();
              }}
              className="font-medium text-accent underline underline-offset-2 hover:text-accent/80 disabled:cursor-not-allowed disabled:opacity-50"
            >
              Restart search
            </button>
          </div>
        ) : (
          <div
            role="alert"
            className="flex items-center justify-center gap-2 border-t border-border-subtle p-2.5 text-xs text-text-muted"
          >
            <span>Could not load more results.</span>
            <button
              type="button"
              disabled={query.isFetching}
              onClick={() => {
                if (query.isFetching) return;
                void query.fetchNextPage({ cancelRefetch: false });
              }}
              className="font-medium text-accent underline underline-offset-2 hover:text-accent/80 disabled:cursor-not-allowed disabled:opacity-50"
            >
              Retry
            </button>
          </div>
        )
      ) : query.hasNextPage ? (
        <div className="border-t border-border-subtle p-2 text-center">
          <button
            type="button"
            disabled={query.isFetching}
            onClick={() => {
              if (query.isFetching) return;
              void query.fetchNextPage({ cancelRefetch: false });
            }}
            className="inline-flex h-8 items-center gap-2 rounded-lg px-3 text-xs font-medium text-accent transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60"
          >
            {query.isFetchingNextPage ? (
              <>
                <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                <span>Loading more results…</span>
              </>
            ) : (
              <span>Load more results</span>
            )}
          </button>
        </div>
      ) : isTruncated ? (
        <p
          role="status"
          className="border-t border-border-subtle px-4 py-2.5 text-center text-xs text-text-muted"
        >
          Showing top results. Refine your query to narrow further.
        </p>
      ) : null}
    </div>
  );
}
