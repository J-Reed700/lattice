import { useCallback, useImperativeHandle, useMemo, useRef, useState, type MouseEvent, type ReactNode, type Ref } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { Plus } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useVirtualizedBlockReveal } from '../hooks/useVirtualizedBlockReveal';
import { selectedRange } from '../model/anchors';
import { buildProseRedline, type RedlineRow } from '../model/proseDiff';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { DiffViewHandle, InlineBlock } from './DiffView';

const NO_BLOCKS: readonly InlineBlock[] = [];
const PAGE_OVERLAP_PX = 48;
const INITIAL_VIRTUAL_RECT = { width: 760, height: 800 };
const VIRTUAL_OVERSCAN = 20;

const escapeAttr = (value: string): string =>
  typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
    ? CSS.escape(value)
    : value.replace(/["\\]/g, '\\$&');

export interface ProseRedlineViewProps {
  path: string;
  base: string | null;
  head: string | null;
  diff: Wire.TextDiffDto;
  selection: LineSelection | null;
  onSelect: (selection: LineSelection | null) => void;
  blocks?: readonly InlineBlock[];
  onAdd?: (target: LineSelection) => void;
  reveal?: string | null;
  onRevealed?: (key: string) => void;
  floating?: { node: ReactNode; room: number } | null;
  ref?: Ref<DiffViewHandle>;
}

function rowMatchesSelection(row: RedlineRow, selection: LineSelection | null, path: string): boolean {
  const range = selectedRange(selection, path, row.anchorSide);
  return range !== null && row.anchorLine >= range.startLine && row.anchorLine <= range.endLine;
}

function rowIsSelectionEnd(row: RedlineRow, selection: LineSelection | null, path: string): boolean {
  const range = selectedRange(selection, path, row.anchorSide);
  return range !== null && row.anchorLine === range.endLine;
}

/**
 * Calm word-level editorial redline view for prose, documents, and drafts.
 *
 * Renders inline emerald insertions with subtle underline and rose deletions
 * with strikethrough, while preserving exact 1-based base/head line numbers so
 * clicking or Shift+clicking lines anchors discussions and chat questions to
 * the exact same backend line coordinates as the code diff view.
 */
export function ProseRedlineView({
  path,
  base,
  head,
  diff,
  selection,
  onSelect,
  blocks = NO_BLOCKS,
  onAdd,
  reveal = null,
  onRevealed,
  floating = null,
  ref,
}: ProseRedlineViewProps) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const codePx = useReviewViewStore((state) => state.codePx);
  const [anchor, setAnchor] = useState<{ side: 'base' | 'head'; line: number } | null>(null);
  const activeChangeIdx = useRef(-1);

  const rows = useMemo(() => buildProseRedline(base, head, diff), [base, head, diff]);

  const changedIndices = useMemo(() => {
    const indices: number[] = [];
    for (let index = 0; index < rows.length; index += 1) {
      if (rows[index].kind !== 'unchanged') indices.push(index);
    }
    return indices;
  }, [rows]);

  const blocksByRowKey = useMemo(() => {
    const map = new Map<string, InlineBlock[]>();
    if (rows.length === 0) return map;
    for (const block of blocks) {
      const exact = rows.find((row) => row.anchorSide === block.side && row.anchorLine === block.endLine);
      const fallback =
        exact ??
        rows.find((row) => (block.side === 'base' ? row.baseLine === block.endLine : row.headLine === block.endLine)) ??
        rows[rows.length - 1];
      const bucket = map.get(fallback.key);
      if (bucket) bucket.push(block);
      else map.set(fallback.key, [block]);
    }
    return map;
  }, [blocks, rows]);

  const fontSizePx = Math.max(13, codePx + 2.5);
  const estimatedRowPx = Math.round(fontSizePx * 1.65);

  const getItemKey = useCallback((index: number) => rows[index]?.key ?? index, [rows]);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollerRef.current,
    getItemKey,
    estimateSize: () => estimatedRowPx,
    measureElement: (element) => {
      const measured = element.getBoundingClientRect().height;
      return measured > 0 ? measured : estimatedRowPx;
    },
    observeElementRect: (instance, cb) => {
      const el = instance.scrollElement;
      if (!el) return;
      const measure = () => {
        const rect = el.getBoundingClientRect();
        cb(rect.height > 0 ? { width: rect.width, height: rect.height } : INITIAL_VIRTUAL_RECT);
      };
      measure();
      if (typeof ResizeObserver === 'undefined') return;
      const observer = new ResizeObserver(measure);
      observer.observe(el);
      return () => observer.disconnect();
    },
    initialRect: INITIAL_VIRTUAL_RECT,
    overscan: VIRTUAL_OVERSCAN,
  });

  const virtualItems = virtualizer.getVirtualItems();
  const virtualRangeKey =
    virtualItems.length === 0
      ? 'empty'
      : `${virtualItems[0].index}:${virtualItems[virtualItems.length - 1].index}:${virtualItems.length}`;

  const targetBlockIndex = useMemo(() => {
    if (reveal === null || rows.length === 0) return null;
    const rowIndex = rows.findIndex((row) => blocksByRowKey.get(row.key)?.some((block) => block.key === reveal));
    return rowIndex >= 0 ? rowIndex : null;
  }, [blocksByRowKey, reveal, rows]);

  useVirtualizedBlockReveal({
    containerRef: scrollerRef,
    reveal,
    targetIndex: targetBlockIndex,
    virtualizer,
    virtualRangeKey,
    onRevealed,
  });

  const handleRowClick = useCallback(
    (row: RedlineRow, event: MouseEvent<HTMLButtonElement>) => {
      const side = row.anchorSide;
      const line = row.anchorLine;
      if (event.shiftKey && anchor?.side === side) {
        const startLine = Math.min(anchor.line, line);
        const endLine = Math.max(anchor.line, line);
        onSelect({ path, side, startLine, lineCount: endLine - startLine + 1 });
        return;
      }
      const existing = selectedRange(selection, path, side);
      if (existing?.startLine === line && existing.endLine === line) {
        setAnchor(null);
        onSelect(null);
        return;
      }
      setAnchor({ side, line });
      onSelect({ path, side, startLine: line, lineCount: 1 });
    },
    [anchor, onSelect, path, selection],
  );

  const handleAddRow = useCallback(
    (row: RedlineRow) => {
      if (!onAdd) return;
      const side = row.anchorSide;
      const line = row.anchorLine;
      const existing = selectedRange(selection, path, side);
      if (existing && line >= existing.startLine && line <= existing.endLine) {
        onAdd({ path, side, startLine: existing.startLine, lineCount: existing.endLine - existing.startLine + 1 });
      } else {
        onAdd({ path, side, startLine: line, lineCount: 1 });
      }
    },
    [onAdd, path, selection],
  );

  useImperativeHandle(
    ref,
    () => ({
      goToChange: (direction) => {
        if (changedIndices.length === 0) return false;
        const count = changedIndices.length;
        const nextIdx =
          activeChangeIdx.current < 0
            ? direction === 1
              ? 0
              : count - 1
            : (activeChangeIdx.current + direction + count) % count;
        activeChangeIdx.current = nextIdx;
        const rowIndex = changedIndices[nextIdx];
        const row = rows[rowIndex];
        if (!row) return false;
        virtualizer.scrollToIndex(rowIndex, { align: 'center' });
        const target = scrollerRef.current?.querySelector<HTMLElement>(`[data-redline-key="${escapeAttr(row.key)}"]`);
        target?.scrollIntoView?.({ block: 'center' });
        return true;
      },
      scrollPage: (direction) => {
        const scroller = scrollerRef.current;
        if (scroller) scroller.scrollTop += direction * Math.max(0, scroller.clientHeight - PAGE_OVERLAP_PX);
      },
      openSearch: () => undefined,
      currentChange: () => {
        if (changedIndices.length === 0) return null;
        const idx = activeChangeIdx.current >= 0 ? activeChangeIdx.current : 0;
        const row = rows[changedIndices[idx]];
        return row ? { path, side: row.anchorSide, startLine: row.anchorLine, lineCount: 1 } : null;
      },
      revealLines: (side, startLine) => {
        const rowIndex = rows.findIndex((candidate) =>
          side === 'base' ? candidate.baseLine === startLine : candidate.headLine === startLine,
        );
        if (rowIndex < 0) return;
        const row = rows[rowIndex];
        virtualizer.scrollToIndex(rowIndex, { align: 'center' });
        const target = scrollerRef.current?.querySelector<HTMLElement>(`[data-redline-key="${escapeAttr(row.key)}"]`);
        target?.scrollIntoView?.({ block: 'center' });
      },
      text: () => null,
      save: () => false,
    }),
    [changedIndices, path, rows, virtualizer],
  );

  return (
    <div
      ref={scrollerRef}
      data-testid="prose-redline-view"
      className="h-full min-h-0 overflow-y-auto bg-bg px-4 py-6 sm:px-8"
    >
      <div
        role="document"
        aria-label={`Redline of ${path}`}
        className="mx-auto max-w-[76ch] font-sans leading-relaxed text-text-primary"
        style={{ fontSize: `${fontSizePx}px` }}
      >
        {rows.length === 0 ? (
          <p className="py-6 text-sm text-text-muted">No text to compare.</p>
        ) : (
          <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative', width: '100%' }}>
            {virtualItems.map((virtualRow) => {
              const index = virtualRow.index;
              const row = rows[index];
              if (!row) return null;
              const isSelected = rowMatchesSelection(row, selection, path);
              const isSelectionEnd = rowIsSelectionEnd(row, selection, path);
              const rowBlocks = blocksByRowKey.get(row.key);
              const lineLabel = row.kind === 'deleted' ? `−${row.baseLine}` : String(row.headLine ?? row.baseLine ?? '');

              return (
                <div
                  key={row.key}
                  ref={virtualizer.measureElement}
                  data-index={index}
                  data-redline-key={row.key}
                  data-row-kind={row.kind}
                  style={{
                    position: 'absolute',
                    top: 0,
                    left: 0,
                    width: '100%',
                    transform: `translateY(${virtualRow.start}px)`,
                  }}
                >
                  <div
                    className={cn(
                      'group relative flex items-start gap-2 rounded-sm border-l-2 py-0.5 pr-2 pl-1.5 transition-colors duration-fast',
                      isSelected
                        ? 'border-accent bg-accent/10'
                        : row.kind === 'added'
                          ? 'border-emerald-500/45 hover:bg-emerald-500/5'
                          : row.kind === 'deleted'
                            ? 'border-rose-500/45 hover:bg-rose-500/5'
                            : row.kind === 'changed'
                              ? 'border-amber-500/40 hover:bg-[hsl(var(--text-primary)/0.025)]'
                              : 'border-transparent hover:bg-[hsl(var(--text-primary)/0.025)]',
                    )}
                  >
                    <div className="flex w-14 shrink-0 select-none items-center justify-end gap-0.5 pt-0.5">
                      {onAdd && (
                        <button
                          type="button"
                          aria-label={`Add comment on ${row.anchorSide} line ${row.anchorLine}`}
                          title={`Comment on line ${row.anchorLine}`}
                          onClick={() => handleAddRow(row)}
                          className="flex h-4 w-4 items-center justify-center rounded-sm text-text-muted opacity-0 transition-opacity hover:bg-accent-muted hover:text-accent focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring group-hover:opacity-100"
                        >
                          <Plus className="h-3 w-3" aria-hidden="true" />
                        </button>
                      )}
                      <button
                        type="button"
                        aria-label={`Select ${row.anchorSide} line ${row.anchorLine}`}
                        aria-pressed={isSelected}
                        onClick={(event) => handleRowClick(row, event)}
                        className={cn(
                          'min-w-[2rem] rounded-sm px-1 text-right font-mono text-[11px] tabular-nums transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                          isSelected
                            ? 'font-medium text-accent'
                            : row.kind === 'deleted'
                              ? 'text-rose-600/70 dark:text-rose-400/70'
                              : 'text-text-muted/55 group-hover:text-text-secondary',
                        )}
                      >
                        {lineLabel}
                      </button>
                    </div>

                    <div
                      className={cn(
                        'min-w-0 flex-1 whitespace-pre-wrap wrap-break-word',
                        row.blank && 'min-h-[1.15em]',
                      )}
                    >
                      {row.blank ? (
                        '\u00a0'
                      ) : (
                        row.runs.map((run, runIndex) => {
                          if (run.kind === 'insert') {
                            return (
                              <ins
                                key={runIndex}
                                className="rounded-[2px] bg-emerald-500/12 px-0.5 text-emerald-700 underline decoration-emerald-500/40 decoration-1 underline-offset-2 dark:text-emerald-300"
                              >
                                {run.text}
                              </ins>
                            );
                          }
                          if (run.kind === 'delete') {
                            return (
                              <del
                                key={runIndex}
                                className="rounded-[2px] bg-rose-500/12 px-0.5 text-rose-700 line-through decoration-rose-500/60 dark:text-rose-300"
                              >
                                {run.text}
                              </del>
                            );
                          }
                          return <span key={runIndex}>{run.text}</span>;
                        })
                      )}
                    </div>
                  </div>

                  {isSelectionEnd && floating && (
                    <div className="my-1.5 ml-16">{floating.node}</div>
                  )}

                  {(rowBlocks?.length ?? 0) > 0 && (
                    <div className="my-2 ml-14 space-y-2">
                      {rowBlocks?.map((block) => (
                        <div key={block.key} data-block-key={block.key}>
                          {block.content}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
