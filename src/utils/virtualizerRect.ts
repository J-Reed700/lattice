import type { Key, Rect, Virtualizer } from '@tanstack/react-virtual';

/**
 * Element rect observer for `@tanstack/react-virtual` that preserves `fallback`
 * when a container reports zero height (e.g. jsdom tests or hidden tabs before
 * layout settles), preventing virtualized lists from collapsing to zero rows.
 */
export function createObserveElementRect(fallback: Rect) {
  return <TScrollElement extends Element, TItemElement extends Element, TKey extends Key>(
    instance: Virtualizer<TScrollElement, TItemElement, TKey>,
    cb: (_rect: Rect) => void,
  ) => {
    const el = instance.scrollElement;
    if (!el) return;
    const measure = () => {
      const rect = el.getBoundingClientRect();
      cb(rect.height > 0 ? { width: rect.width, height: rect.height } : fallback);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  };
}
