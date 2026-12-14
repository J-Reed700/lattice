import { useEffect, useRef, type RefObject } from 'react';

const MAX_SETTLE_FRAMES = 6;

const escapeAttr = (value: string): string =>
  typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
    ? CSS.escape(value)
    : value.replace(/["\\]/g, '\\$&');

export interface VirtualBlockScroller {
  scrollToIndex: (index: number, options?: { align?: 'start' | 'center' | 'end' | 'auto' }) => void;
}

export interface UseVirtualizedBlockRevealOptions {
  containerRef: RefObject<HTMLElement | null>;
  reveal: string | null;
  /** Zero-based virtual row index containing `reveal`, or `null` when unmatched. */
  targetIndex: number | null;
  virtualizer: VirtualBlockScroller;
  /** Lightweight primitive summary of the currently mounted virtual slice. */
  virtualRangeKey: string;
  onRevealed?: (key: string) => void;
  /** When false (e.g. while switching from Rendered to Lines), wait before scrolling. */
  enabled?: boolean;
}

/**
 * Scrolls a virtualized prose view to a target discussion block and invokes
 * `onRevealed` once the block's `[data-block-key=...]` element has actually
 * mounted in the DOM.
 *
 * Because `@tanstack/react-virtual` mounts the destination row asynchronously
 * after `scrollToIndex`, calling `querySelector` synchronously right after
 * `scrollToIndex` returns `null` for distant rows in long files. Re-checking
 * whenever `virtualRangeKey` updates (plus a short rAF settle window) finishes
 * the reveal cleanly and lets repeated clicks on the same comment work again.
 */
export function useVirtualizedBlockReveal({
  containerRef,
  reveal,
  targetIndex,
  virtualizer,
  virtualRangeKey,
  onRevealed,
  enabled = true,
}: UseVirtualizedBlockRevealOptions): void {
  const scrolledTargetRef = useRef<string | null>(null);
  const onRevealedRef = useRef(onRevealed);

  useEffect(() => {
    onRevealedRef.current = onRevealed;
  }, [onRevealed]);

  useEffect(() => {
    if (reveal === null) {
      scrolledTargetRef.current = null;
      return;
    }
    if (!enabled) return;

    const container = containerRef.current;
    if (!container) return;

    const selector = `[data-block-key="${escapeAttr(reveal)}"]`;

    const finishIfMounted = (): boolean => {
      const target = container.querySelector<HTMLElement>(selector);
      if (!target) return false;
      target.scrollIntoView?.({ block: 'center' });
      scrolledTargetRef.current = null;
      onRevealedRef.current?.(reveal);
      return true;
    };

    if (finishIfMounted()) return;

    if (targetIndex === null) {
      // No row in this view can render `reveal`; clear so later clicks are never wedged.
      scrolledTargetRef.current = null;
      onRevealedRef.current?.(reveal);
      return;
    }

    const scrollToken = `${reveal}:${targetIndex}`;
    if (scrolledTargetRef.current !== scrollToken) {
      scrolledTargetRef.current = scrollToken;
      virtualizer.scrollToIndex(targetIndex, { align: 'center' });
      if (finishIfMounted()) return;
    }

    if (typeof requestAnimationFrame !== 'function') {
      scrolledTargetRef.current = null;
      onRevealedRef.current?.(reveal);
      return;
    }

    let cancelled = false;
    let frameId = 0;
    let remaining = MAX_SETTLE_FRAMES;

    const retry = () => {
      if (cancelled) return;
      if (finishIfMounted()) return;
      remaining -= 1;
      if (remaining > 0) {
        virtualizer.scrollToIndex(targetIndex, { align: 'center' });
        if (finishIfMounted()) return;
        frameId = requestAnimationFrame(retry);
      } else {
        scrolledTargetRef.current = null;
        onRevealedRef.current?.(reveal);
      }
    };

    frameId = requestAnimationFrame(retry);
    return () => {
      cancelled = true;
      cancelAnimationFrame(frameId);
    };
  }, [containerRef, enabled, reveal, targetIndex, virtualRangeKey, virtualizer]);
}
