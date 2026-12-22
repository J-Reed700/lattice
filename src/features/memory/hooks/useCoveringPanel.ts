import { useCallback, useEffect, useRef } from 'react';

import { useMediaQuery } from '@/hooks/useMediaQuery';
import { focusReturnTarget } from '@/lib/focusReturn';

/** The same test as Tailwind's `max-lg`, below which the panel lies over the list. */
const COVERS_LIST_MEDIA = 'not all and (min-width: 64rem)';

const rowOf = (memoryId: string) =>
  Array.from(document.querySelectorAll<HTMLElement>('[data-memory-open]')).find(
    (row) => row.dataset.memoryOpen === memoryId,
  );

/**
 * Keyboard behaviour of the details panel while it covers the list: it takes
 * focus as it opens, Escape closes it, and closing it hands focus back to the
 * row it was opened from. Beside the list, focus is left alone.
 */
export function useCoveringPanel(memoryId: string | null, onClose: () => void) {
  const coversList = useMediaQuery(COVERS_LIST_MEDIA);
  const panelRef = useRef<HTMLElement>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!coversList || !memoryId) return;
    const from = focusReturnTarget();
    if (from?.hasAttribute('data-memory-open')) openerRef.current = from;
    panelRef.current?.focus();
  }, [coversList, memoryId]);

  const close = useCallback(() => {
    if (coversList && memoryId) {
      // The opening row may be gone: scrolled out of the page, or corrected.
      const opener = openerRef.current?.isConnected ? openerRef.current : rowOf(memoryId);
      opener?.focus();
    }
    openerRef.current = null;
    onClose();
  }, [coversList, memoryId, onClose]);

  useEffect(() => {
    if (!coversList || !memoryId) return;
    const closeOnEscape = (event: KeyboardEvent) => {
      // A select, popover or dialog above the panel takes Escape first, and says
      // so by preventing its default.
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      event.preventDefault();
      close();
    };
    document.addEventListener('keydown', closeOnEscape);
    return () => document.removeEventListener('keydown', closeOnEscape);
  }, [coversList, memoryId, close]);

  return { panelRef, close };
}
