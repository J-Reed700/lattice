import { useLayoutEffect, useRef, useState } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';

import type { SearchResult as SearchResultType } from '@/types';
import { createObserveElementRect } from '@/utils/virtualizerRect';

import { SearchResult } from '../SearchResult';

const ESTIMATED_RESULT_HEIGHT = 112;
const INITIAL_RESULTS_RECT = { width: 640, height: 800 };
const OBSERVE_RESULTS_RECT = createObserveElementRect(INITIAL_RESULTS_RECT);

function findScrollAncestor(element: HTMLElement | null): HTMLElement | null {
  let parent = element?.parentElement ?? null;
  while (parent) {
    const { overflowY } = window.getComputedStyle(parent);
    if (overflowY === 'auto' || overflowY === 'scroll') return parent;
    parent = parent.parentElement;
  }
  return null;
}

interface VirtualizedSearchResultsProps {
  results: SearchResultType[];
  query?: string;
  selectedId?: string | null;
  showQuickPreviewAction?: boolean;
  onResultSelect?: (result: SearchResultType) => void;
  onResultOpen?: (result: SearchResultType) => void;
}

export function VirtualizedSearchResults({
  results,
  query,
  selectedId,
  showQuickPreviewAction = false,
  onResultSelect,
  onResultOpen,
}: VirtualizedSearchResultsProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const scrollElRef = useRef<HTMLElement | null>(null);
  const [scrollMargin, setScrollMargin] = useState(0);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const scrollEl = findScrollAncestor(container);
    scrollElRef.current = scrollEl;
    if (!container || !scrollEl) {
      setScrollMargin(0);
      return;
    }
    const updateMargin = () => {
      const containerRect = container.getBoundingClientRect();
      const scrollRect = scrollEl.getBoundingClientRect();
      const next = Math.max(0, Math.round(containerRect.top - scrollRect.top + scrollEl.scrollTop));
      setScrollMargin((prev) => (prev === next ? prev : next));
    };
    updateMargin();
    if (typeof ResizeObserver !== 'function') return;
    const observer = new ResizeObserver(updateMargin);
    observer.observe(scrollEl);
    if (scrollEl.firstElementChild) observer.observe(scrollEl.firstElementChild);
    return () => observer.disconnect();
  }, [results.length]);

  const virtualizer = useVirtualizer({
    count: results.length,
    getScrollElement: () => scrollElRef.current,
    scrollMargin,
    estimateSize: () => ESTIMATED_RESULT_HEIGHT,
    getItemKey: (index) => results[index]?.id ?? index,
    measureElement: (element) => {
      const measured = element.getBoundingClientRect().height;
      return measured > 0 ? measured : ESTIMATED_RESULT_HEIGHT;
    },
    observeElementRect: OBSERVE_RESULTS_RECT,
    initialRect: INITIAL_RESULTS_RECT,
    overscan: 6,
    useAnimationFrameWithResizeObserver: true,
  });

  return (
    <div
      ref={containerRef}
      className="overflow-hidden rounded-xl border border-border-subtle bg-surface shadow-sm"
    >
      <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
        {virtualizer.getVirtualItems().map((virtualRow) => {
          const result = results[virtualRow.index]!;
          return (
            <div
              key={result.id}
              data-index={virtualRow.index}
              ref={virtualizer.measureElement}
              className={virtualRow.index < results.length - 1 ? 'border-b border-border-subtle' : undefined}
              style={{
                position: 'absolute',
                top: 0,
                left: 0,
                width: '100%',
                transform: `translateY(${virtualRow.start - scrollMargin}px)`,
              }}
            >
              <SearchResult
                result={result}
                query={query}
                isSelected={selectedId === result.id}
                showQuickPreviewAction={showQuickPreviewAction}
                onSelect={onResultSelect}
                onOpen={onResultOpen}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}
