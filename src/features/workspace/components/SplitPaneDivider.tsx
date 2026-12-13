import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from 'react';

import { cn } from '@/lib/utils';

import { clampSplitRatio, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO } from '../model/surfaces';

const KEY_STEP = 0.02;
const LARGE_KEY_STEP = 0.05;

export interface SplitPaneDividerProps {
  /** Primary pane share in [MIN_SPLIT_RATIO, MAX_SPLIT_RATIO]. */
  ratio: number;
  containerRef: RefObject<HTMLDivElement | null>;
  onResize: (ratio: number) => void;
  onReset: () => void;
}

/**
 * Draggable vertical divider between the primary and secondary workspace panes.
 * Supports pointer dragging, keyboard adjustment, and double-click to reset 50/50.
 */
export function SplitPaneDivider({
  ratio,
  containerRef,
  onResize,
  onReset,
}: SplitPaneDividerProps) {
  const dragRef = useRef<{ pointerId: number } | null>(null);
  const [dragging, setDragging] = useState(false);

  // Prevent text selection sweeps while dragging across panes.
  useEffect(() => {
    if (!dragging) return;
    const previousUserSelect = document.body.style.userSelect;
    const previousCursor = document.body.style.cursor;
    document.body.style.userSelect = 'none';
    document.body.style.cursor = 'col-resize';
    return () => {
      document.body.style.userSelect = previousUserSelect;
      document.body.style.cursor = previousCursor;
    };
  }, [dragging]);

  const computeRatioFromClientX = (clientX: number): number | null => {
    const container = containerRef.current;
    if (!container) return null;
    const rect = container.getBoundingClientRect();
    if (rect.width <= 0) return null;
    return clampSplitRatio((clientX - rect.left) / rect.width);
  };

  const handlePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.focus();
    if (typeof event.currentTarget.setPointerCapture === 'function') {
      event.currentTarget.setPointerCapture(event.pointerId);
    }
    dragRef.current = { pointerId: event.pointerId };
    setDragging(true);
  };

  const handlePointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    const next = computeRatioFromClientX(event.clientX);
    if (next !== null) onResize(next);
  };

  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    if (
      typeof event.currentTarget.hasPointerCapture === 'function' &&
      event.currentTarget.hasPointerCapture(event.pointerId)
    ) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    dragRef.current = null;
    setDragging(false);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.shiftKey ? LARGE_KEY_STEP : KEY_STEP;
    switch (event.key) {
      case 'ArrowLeft':
        event.preventDefault();
        onResize(clampSplitRatio(ratio - step));
        break;
      case 'ArrowRight':
        event.preventDefault();
        onResize(clampSplitRatio(ratio + step));
        break;
      case 'Home':
        event.preventDefault();
        onResize(MIN_SPLIT_RATIO);
        break;
      case 'End':
        event.preventDefault();
        onResize(MAX_SPLIT_RATIO);
        break;
      case 'Enter':
        event.preventDefault();
        onReset();
        break;
      default:
        break;
    }
  };

  const percent = Math.round(ratio * 100);

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize split panes"
      aria-valuemin={Math.round(MIN_SPLIT_RATIO * 100)}
      aria-valuemax={Math.round(MAX_SPLIT_RATIO * 100)}
      aria-valuenow={percent}
      aria-valuetext={`${percent}% primary pane`}
      tabIndex={0}
      data-testid="workspace-split-divider"
      data-dragging={dragging || undefined}
      title="Drag to resize · Double-click to reset 50/50"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onDoubleClick={onReset}
      onKeyDown={handleKeyDown}
      className={cn(
        'group relative z-10 flex w-2 shrink-0 cursor-col-resize items-center justify-center bg-transparent transition-colors duration-fast',
        'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          'h-full w-px bg-border-subtle transition-[width,background-color] duration-fast',
          dragging
            ? 'w-[2px] bg-accent'
            : 'group-hover:w-[2px] group-hover:bg-accent/70 group-focus-visible:w-[2px] group-focus-visible:bg-accent',
        )}
      />
      <span
        aria-hidden="true"
        className={cn(
          'pointer-events-none absolute h-8 w-1 rounded-full transition-colors duration-fast',
          dragging ? 'bg-accent' : 'bg-transparent group-hover:bg-accent/40',
        )}
      />
    </div>
  );
}
