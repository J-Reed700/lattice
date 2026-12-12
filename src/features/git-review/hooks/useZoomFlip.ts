import { useCallback, useLayoutEffect, useRef } from 'react';

import type { ZoomLevel } from '../model/zoom';

/** How long a file takes to grow from its tile into its column, or shrink back. */
export const FLIP_MS = 220;
const FLIP_EASING = 'cubic-bezier(0.23, 1, 0.32, 1)';

/** The element that stands for a file on screen: a tile on the map, a slot in the strip. */
function elementOf(path: string): HTMLElement | null {
  for (const element of document.querySelectorAll<HTMLElement>('[data-flip]')) {
    if (element.dataset.flip === path) return element;
  }
  return null;
}

const prefersReducedMotion = (): boolean =>
  typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

/**
 * The shared-element transition between zoom levels (design §12.12), so a
 * change of level is never a jump: the file the reader was looking at is where
 * it was, and moves to where it is. Call `capture(path)` just before the level
 * changes; once the new level has rendered, the element for that file is
 * played from the old rectangle to its own (a transform only, so it costs the
 * compositor, not layout).
 *
 * Nothing moves for a reader who asked for less motion, or where the
 * environment cannot animate.
 */
export function useZoomFlip(zoom: ZoomLevel): { capture: (path: string | null) => void } {
  const from = useRef<{ path: string; rect: DOMRect } | null>(null);

  const capture = useCallback((path: string | null) => {
    from.current = null;
    if (path === null) return;
    const element = elementOf(path);
    if (element) from.current = { path, rect: element.getBoundingClientRect() };
  }, []);

  useLayoutEffect(() => {
    const start = from.current;
    from.current = null;
    if (!start || prefersReducedMotion()) return;
    const element = elementOf(start.path);
    if (!element || typeof element.animate !== 'function') return;
    const end = element.getBoundingClientRect();
    if (end.width === 0 || end.height === 0 || start.rect.width === 0 || start.rect.height === 0) return;
    const dx = start.rect.left - end.left;
    const dy = start.rect.top - end.top;
    const sx = start.rect.width / end.width;
    const sy = start.rect.height / end.height;
    // Nothing to play when the file did not move or change size.
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.01 && Math.abs(sy - 1) < 0.01) return;
    const animation = element.animate(
      [
        { transformOrigin: 'top left', transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})`, opacity: 0.55 },
        { transformOrigin: 'top left', transform: 'none', opacity: 1 },
      ],
      { duration: FLIP_MS, easing: FLIP_EASING },
    );
    return () => animation.cancel();
  }, [zoom]);

  return { capture };
}
