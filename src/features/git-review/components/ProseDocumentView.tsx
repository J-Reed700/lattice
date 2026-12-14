import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type MouseEvent, type ReactNode, type Ref } from 'react';

import { useVirtualizer } from '@tanstack/react-virtual';
import { Plus } from 'lucide-react';

import { TiptapViewer } from '@/components/TiptapEditor';
import type { ChatFigure } from '@/components/TiptapEditor/extensions/chatImage';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { cn } from '@/lib/utils';

import { useVirtualizedBlockReveal } from '../hooks/useVirtualizedBlockReveal';
import { selectedRange, textLines } from '../model/anchors';
import { isMarkdownPath } from '../model/contentKind';
import { prepareMarkdown } from '../model/forgeMarkdown';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { DiffViewHandle, InlineBlock } from './DiffView';

type DocumentDisplayMode = 'lines' | 'rendered';

const DISPLAY_MODES: ReadonlyArray<{ id: DocumentDisplayMode; label: string }> = [
  { id: 'lines', label: 'Lines' },
  { id: 'rendered', label: 'Rendered' },
];

const NO_BLOCKS: readonly InlineBlock[] = [];
const NO_PICTURES: readonly ChatFigure[] = [];
const PAGE_OVERLAP_PX = 48;
const INITIAL_VIRTUAL_RECT = { width: 760, height: 800 };
const VIRTUAL_OVERSCAN = 20;

export interface ProseDocumentViewProps {
  path: string;
  text: string;
  selection: LineSelection | null;
  onSelect: (selection: LineSelection | null) => void;
  blocks?: readonly InlineBlock[];
  onAdd?: (target: LineSelection) => void;
  reveal?: string | null;
  onRevealed?: (key: string) => void;
  floating?: { node: ReactNode; room: number } | null;
  ref?: Ref<DiffViewHandle>;
}

/**
 * Calm editorial single-document reading & annotation surface.
 *
 * Replaces walls of green `+` diff lines when reviewing a standalone document:
 * readable prose measure, subtle clickable margin line numbers for anchoring
 * discussions or chat questions, inline discussion threads below their target
 * lines, and an optional Rendered / Lines toggle for Markdown documents.
 */
export function ProseDocumentView({
  path,
  text,
  selection,
  onSelect,
  blocks = NO_BLOCKS,
  onAdd,
  reveal = null,
  onRevealed,
  floating = null,
  ref,
}: ProseDocumentViewProps) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const codePx = useReviewViewStore((state) => state.codePx);
  const markdown = isMarkdownPath(path);
  const [displayMode, setDisplayMode] = useState<DocumentDisplayMode>('lines');
  const [anchorLine, setAnchorLine] = useState<number | null>(null);
  const [pendingReveal, setPendingReveal] = useState<{ line: number; token: number } | null>(null);
  const revealTokenRef = useRef(0);

  const lines = useMemo(() => textLines(text), [text]);
  const preparedMarkdown = useMemo(
    () => (markdown && displayMode === 'rendered' ? prepareMarkdown(text, null, 'links').text : ''),
    [displayMode, markdown, text],
  );
  const picked = selectedRange(selection, path, 'head');

  const blocksByLine = useMemo(() => {
    const map = new Map<number, InlineBlock[]>();
    const maxLine = Math.max(1, lines.length);
    for (const block of blocks) {
      const target = Math.min(Math.max(1, block.endLine), maxLine);
      const bucket = map.get(target);
      if (bucket) bucket.push(block);
      else map.set(target, [block]);
    }
    return map;
  }, [blocks, lines.length]);

  const fontSizePx = Math.max(13, codePx + 2.5);
  const estimatedRowPx = Math.round(fontSizePx * 1.65);

  const virtualizer = useVirtualizer({
    count: displayMode === 'lines' ? lines.length : 0,
    getScrollElement: () => scrollerRef.current,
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
    if (reveal === null || lines.length === 0) return null;
    const matched = blocks.find((block) => block.key === reveal);
    if (!matched) return null;
    return Math.min(Math.max(0, matched.endLine - 1), lines.length - 1);
  }, [blocks, lines.length, reveal]);

  useEffect(() => {
    if (reveal !== null && displayMode === 'rendered' && targetBlockIndex !== null) {
      setDisplayMode('lines');
    }
  }, [displayMode, reveal, targetBlockIndex]);

  useVirtualizedBlockReveal({
    containerRef: scrollerRef,
    reveal,
    targetIndex: targetBlockIndex,
    virtualizer,
    virtualRangeKey,
    onRevealed,
    enabled: displayMode === 'lines' || targetBlockIndex === null,
  });

  const handleLineClick = useCallback(
    (lineNo: number, event: MouseEvent<HTMLButtonElement>) => {
      if (event.shiftKey && anchorLine !== null) {
        const startLine = Math.min(anchorLine, lineNo);
        const endLine = Math.max(anchorLine, lineNo);
        onSelect({ path, side: 'head', startLine, lineCount: endLine - startLine + 1 });
        return;
      }
      if (picked?.startLine === lineNo && picked.endLine === lineNo) {
        setAnchorLine(null);
        onSelect(null);
        return;
      }
      setAnchorLine(lineNo);
      onSelect({ path, side: 'head', startLine: lineNo, lineCount: 1 });
    },
    [anchorLine, onSelect, path, picked],
  );

  const handleAddLine = useCallback(
    (lineNo: number) => {
      if (!onAdd) return;
      if (picked && lineNo >= picked.startLine && lineNo <= picked.endLine) {
        onAdd({ path, side: 'head', startLine: picked.startLine, lineCount: picked.endLine - picked.startLine + 1 });
      } else {
        onAdd({ path, side: 'head', startLine: lineNo, lineCount: 1 });
      }
    },
    [onAdd, path, picked],
  );

  useEffect(() => {
    if (pendingReveal === null || displayMode !== 'lines') return;
    if (lines.length > 0) {
      const index = Math.min(Math.max(0, pendingReveal.line - 1), lines.length - 1);
      virtualizer.scrollToIndex(index, { align: 'center' });
    }
    const target = scrollerRef.current?.querySelector<HTMLElement>(`[data-prose-line="${pendingReveal.line}"]`);
    target?.scrollIntoView?.({ block: 'center' });
    setPendingReveal(null);
  }, [displayMode, lines.length, pendingReveal, virtualizer]);

  useImperativeHandle(
    ref,
    () => ({
      goToChange: () => false,
      scrollPage: (direction) => {
        const scroller = scrollerRef.current;
        if (scroller) scroller.scrollTop += direction * Math.max(0, scroller.clientHeight - PAGE_OVERLAP_PX);
      },
      openSearch: () => undefined,
      currentChange: () => null,
      revealLines: (_side, startLine) => {
        setDisplayMode('lines');
        revealTokenRef.current += 1;
        setPendingReveal({ line: startLine, token: revealTokenRef.current });
      },
      text: () => null,
      save: () => false,
    }),
    [],
  );

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg" data-testid="prose-document-view">
      {markdown && (
        <div className="flex shrink-0 items-center justify-between border-b border-border-subtle bg-surface/50 px-4 py-1.5">
          <span className="text-xs text-text-muted">Document reading view</span>
          <NavigationTabs<DocumentDisplayMode>
            label="Document display"
            appearance="segmented"
            value={displayMode}
            options={DISPLAY_MODES}
            onValueChange={setDisplayMode}
          />
        </div>
      )}

      <div ref={scrollerRef} className="min-h-0 flex-1 overflow-y-auto px-4 py-6 sm:px-8">
        {markdown && displayMode === 'rendered' ? (
          <article
            className="mx-auto max-w-[74ch] font-sans leading-relaxed text-text-primary wrap-break-word"
            style={{ fontSize: `${fontSizePx}px` }}
          >
            <TiptapViewer content={preparedMarkdown} diagrams={false} images={NO_PICTURES} />
            {blocks.length > 0 && (
              <section aria-label="Document discussions" className="mt-8 space-y-3 border-t border-border-subtle pt-4">
                <p className="text-xs font-medium text-text-muted">
                  Annotations ({blocks.length}) — switch to Lines to view inline
                </p>
                {blocks.map((block) => (
                  <div key={block.key} data-block-key={block.key}>
                    {block.content}
                  </div>
                ))}
              </section>
            )}
          </article>
        ) : (
          <div
            role="document"
            aria-label={path}
            className="mx-auto max-w-[74ch] font-sans leading-relaxed text-text-primary"
            style={{ fontSize: `${fontSizePx}px` }}
          >
            {lines.length === 0 ? (
              <p className="py-6 text-sm text-text-muted">This document has no text yet.</p>
            ) : (
              <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative', width: '100%' }}>
                {virtualItems.map((virtualRow) => {
                  const index = virtualRow.index;
                  const lineText = lines[index] ?? '';
                  const lineNo = index + 1;
                  const isSelected = picked !== null && lineNo >= picked.startLine && lineNo <= picked.endLine;
                  const isSelectionEnd = picked !== null && lineNo === picked.endLine;
                  const lineBlocks = blocksByLine.get(lineNo);
                  const isBlank = lineText.trim() === '';

                  return (
                    <div
                      key={lineNo}
                      ref={virtualizer.measureElement}
                      data-index={index}
                      data-prose-line={lineNo}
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
                          'group relative flex items-start gap-2 rounded-sm border-l-2 py-0.5 pr-2 pl-1 transition-colors duration-fast',
                          isSelected
                            ? 'border-accent bg-accent/10'
                            : 'border-transparent hover:bg-[hsl(var(--text-primary)/0.025)]',
                        )}
                      >
                        <div className="flex w-12 shrink-0 select-none items-center justify-end gap-0.5 pt-0.5">
                          {onAdd && (
                            <button
                              type="button"
                              aria-label={`Add comment on line ${lineNo}`}
                              title={`Comment on line ${lineNo}`}
                              onClick={() => handleAddLine(lineNo)}
                              className="flex h-4 w-4 items-center justify-center rounded-sm text-text-muted opacity-0 transition-opacity hover:bg-accent-muted hover:text-accent focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring group-hover:opacity-100"
                            >
                              <Plus className="h-3 w-3" aria-hidden="true" />
                            </button>
                          )}
                          <button
                            type="button"
                            aria-label={`Select line ${lineNo}`}
                            aria-pressed={isSelected}
                            onClick={(event) => handleLineClick(lineNo, event)}
                            className={cn(
                              'min-w-[1.75rem] rounded-sm px-1 text-right font-mono text-[11px] tabular-nums transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                              isSelected
                                ? 'font-medium text-accent'
                                : 'text-text-muted/55 group-hover:text-text-secondary',
                            )}
                          >
                            {lineNo}
                          </button>
                        </div>
                        <div
                          className={cn(
                            'min-w-0 flex-1 whitespace-pre-wrap wrap-break-word',
                            isBlank && 'min-h-[1.15em]',
                          )}
                        >
                          {isBlank ? '\u00a0' : lineText}
                        </div>
                      </div>

                      {isSelectionEnd && floating && (
                        <div className="my-1.5 ml-14">{floating.node}</div>
                      )}

                      {(lineBlocks?.length ?? 0) > 0 && (
                        <div className="my-2 ml-12 space-y-2">
                          {lineBlocks?.map((block) => (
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
        )}
      </div>
    </div>
  );
}
