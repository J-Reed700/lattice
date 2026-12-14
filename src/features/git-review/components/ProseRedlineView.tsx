import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type MouseEvent, type ReactNode, type Ref } from 'react';

import { Plus } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { selectedRange } from '../model/anchors';
import { buildProseRedline, type RedlineRow } from '../model/proseDiff';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { DiffViewHandle, InlineBlock } from './DiffView';

const NO_BLOCKS: readonly InlineBlock[] = [];
const PAGE_OVERLAP_PX = 48;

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

  useEffect(() => {
    if (reveal === null) return;
    const container = scrollerRef.current;
    if (!container) return;
    const target = container.querySelector<HTMLElement>(`[data-block-key="${escapeAttr(reveal)}"]`);
    if (target) {
      target.scrollIntoView?.({ block: 'center' });
      onRevealed?.(reveal);
    }
  }, [blocks, onRevealed, reveal]);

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
        const row = rows[changedIndices[nextIdx]];
        if (!row) return false;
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
        const row = rows.find((candidate) =>
          side === 'base' ? candidate.baseLine === startLine : candidate.headLine === startLine,
        );
        if (!row) return;
        const target = scrollerRef.current?.querySelector<HTMLElement>(`[data-redline-key="${escapeAttr(row.key)}"]`);
        target?.scrollIntoView?.({ block: 'center' });
      },
      text: () => null,
      save: () => false,
    }),
    [changedIndices, path, rows],
  );

  const fontSizePx = Math.max(13, codePx + 2.5);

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
          rows.map((row) => {
            const isSelected = rowMatchesSelection(row, selection, path);
            const isSelectionEnd = rowIsSelectionEnd(row, selection, path);
            const rowBlocks = blocksByRowKey.get(row.key);
            const lineLabel = row.kind === 'deleted' ? `−${row.baseLine}` : String(row.headLine ?? row.baseLine ?? '');

            return (
              <div key={row.key} data-redline-key={row.key} data-row-kind={row.kind}>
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
          })
        )}
      </div>
    </div>
  );
}
