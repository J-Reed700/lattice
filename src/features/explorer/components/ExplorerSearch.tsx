import { useEffect, useRef, useState } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { Search, X } from 'lucide-react';

import { useExplorerSearchQuery } from '@/features/explorer/api/queries';
import { useExplorerStore } from '@/features/explorer/stores/explorerStore';
import { createObserveElementRect } from '@/utils/virtualizerRect';

const MIN_QUERY = 2;
const DEBOUNCE_MS = 250;
const INITIAL_MAX_RESULTS = 200;
const MAX_RESULTS_STEP = 500;
const MATCH_ROW_HEIGHT = 44;
const INITIAL_SEARCH_RECT = { width: 260, height: 600 };
const OBSERVE_SEARCH_RECT = createObserveElementRect(INITIAL_SEARCH_RECT);

/**
 * Search the folder's text. While there is a query its matches replace the
 * tree; picking one opens the file on that line. Ignored files are skipped by
 * the backend, as they are for the model.
 */
export function ExplorerSearch({ root, onActiveChange }: { root: string; onActiveChange: (_active: boolean) => void }) {
  const reveal = useExplorerStore((state) => state.reveal);
  const [input, setInput] = useState('');
  const [query, setQuery] = useState('');

  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(input.trim()), DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [input]);

  const searchScope = `${root}\0${query}`;
  const [limitState, setLimitState] = useState<{ scope: string; maxResults: number }>({
    scope: searchScope,
    maxResults: INITIAL_MAX_RESULTS,
  });
  const maxResults = limitState.scope === searchScope ? limitState.maxResults : INITIAL_MAX_RESULTS;

  const active = query.length >= MIN_QUERY;
  useEffect(() => onActiveChange(active), [active, onActiveChange]);

  const scrollRef = useRef<HTMLDivElement>(null);
  const results = useExplorerSearchQuery(root, query, active, maxResults);
  const matches = results.data?.matches ?? [];

  const virtualizer = useVirtualizer({
    count: matches.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => MATCH_ROW_HEIGHT,
    getItemKey: (index) => {
      const match = matches[index];
      return match ? `${match.path}:${match.line}:${match.column}` : index;
    },
    observeElementRect: OBSERVE_SEARCH_RECT,
    initialRect: INITIAL_SEARCH_RECT,
    overscan: 10,
  });

  return (
    <>
      <div className="relative flex h-9 shrink-0 items-center border-b border-border-subtle px-2">
        <Search className="pointer-events-none absolute left-4 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <input
          type="search"
          value={input}
          onChange={(event) => setInput(event.target.value)}
          onKeyDown={(event) => { if (event.key === 'Escape') setInput(''); }}
          placeholder="Search"
          aria-label="Search in folder"
          className="h-[26px] w-full rounded-md bg-[hsl(var(--text-primary)/0.04)] pl-7 pr-7 text-ui text-text-primary placeholder:text-text-muted focus:outline-hidden focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-search-cancel-button]:hidden"
        />
        {input && (
          <button
            type="button"
            aria-label="Clear search"
            onClick={() => setInput('')}
            className="absolute right-3.5 top-1/2 inline-flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded-sm text-text-tertiary hover:text-text-primary"
          >
            <X className="h-3 w-3" strokeWidth={2} />
          </button>
        )}
      </div>
      {active && (
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto py-1" aria-label="Search results">
          {results.isPending ? (
            <p className="px-4 py-2 text-xs text-text-muted">Searching…</p>
          ) : results.isError ? (
            <p role="alert" className="px-4 py-2 text-xs text-danger-fg">{results.error.message}</p>
          ) : matches.length === 0 ? (
            <p className="px-4 py-2 text-xs text-text-muted">No matches in {results.data.filesScanned.toLocaleString()} files.</p>
          ) : (
            <>
              <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
                {virtualizer.getVirtualItems().map((virtualRow) => {
                  const match = matches[virtualRow.index]!;
                  return (
                    <button
                      key={`${match.path}:${match.line}:${match.column}`}
                      type="button"
                      onClick={() => reveal(match.path, { startLine: match.line, endLine: match.line })}
                      className="row-hover absolute left-0 right-0 top-0 flex w-full flex-col px-3 py-1 text-left"
                      style={{
                        height: MATCH_ROW_HEIGHT,
                        transform: `translateY(${virtualRow.start}px)`,
                      }}
                    >
                      <span className="truncate text-xs text-text-muted">{match.path}:{match.line}</span>
                      <span className="truncate font-mono text-xs text-text-primary">{match.preview.trim()}</span>
                    </button>
                  );
                })}
              </div>
              {results.data.truncated && (
                <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xxs text-text-muted">
                  <span>More matches than shown. Narrow the search.</span>
                  <button
                    type="button"
                    disabled={results.isFetching}
                    onClick={() => setLimitState({ scope: searchScope, maxResults: maxResults + MAX_RESULTS_STEP })}
                    className="font-medium text-text-secondary transition-colors hover:text-text-primary disabled:opacity-50"
                  >
                    {results.isFetching ? 'Loading…' : 'Show more matches'}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </>
  );
}
