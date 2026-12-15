import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import { Bookmark, MessageSquare, NotebookPen } from 'lucide-react';
import { createPortal } from 'react-dom';

import type { TextSelectionState } from '../hooks/useTextSelection';

/**
 * Capture actions shown over a text selection.
 *
 * Rendered through a portal with `position: fixed` and the raw viewport rect,
 * so it stays put whatever scroll container it happens to be over. Every button
 * cancels `mousedown` — without that the selection collapses before the click
 * handler ever sees it.
 *
 * All three actions are always available, so there is no disabled variant.
 */

export interface SelectionToolbarProps {
  selection: TextSelectionState;
  onReference?: (_text: string) => void | Promise<void>;
  onAddToJournal: (_text: string) => void | Promise<void>;
  onAskAbout?: (_text: string) => void;
}

const BUTTON_CLASS =
  'inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-xs font-medium text-text-primary transition-colors duration-fast hover:bg-surface-raised hover:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

export function SelectionToolbar({
  selection,
  onReference,
  onAddToJournal,
  onAskAbout,
}: SelectionToolbarProps) {
  const prefersReducedMotion = useReducedMotion();

  if (typeof document === 'undefined') return null;

  const visible = Boolean(selection.text && selection.rect);
  const rect = selection.rect;

  return createPortal(
    <AnimatePresence>
      {visible && rect && (
        <motion.div
          initial={prefersReducedMotion ? undefined : { opacity: 0, y: 4 }}
          animate={prefersReducedMotion ? undefined : { opacity: 1, y: 0 }}
          exit={prefersReducedMotion ? undefined : { opacity: 0, y: 4 }}
          transition={{ duration: 0.12, ease: [0.22, 1, 0.36, 1] }}
          style={{
            position: 'fixed',
            top: rect.top - 40,
            left: rect.left + rect.width / 2,
            transform: 'translateX(-50%)',
            zIndex: 60,
          }}
          className="pointer-events-auto flex items-center gap-0.5 rounded-lg border border-border-default bg-surface-overlay p-1 shadow-lg"
        >
          {onReference && (
            <button
              type="button"
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => void onReference(selection.text)}
              className={BUTTON_CLASS}
            >
              <Bookmark className="h-3 w-3" strokeWidth={1.75} />
              Reference
            </button>
          )}
          <button
            type="button"
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => void onAddToJournal(selection.text)}
            className={BUTTON_CLASS}
          >
            <NotebookPen className="h-3 w-3" strokeWidth={1.75} />
            Add to journal
          </button>
          {onAskAbout && (
            <button
              type="button"
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => onAskAbout(selection.text)}
              className={BUTTON_CLASS}
            >
              <MessageSquare className="h-3 w-3" strokeWidth={1.75} />
              Ask about this
            </button>
          )}
        </motion.div>
      )}
    </AnimatePresence>,
    document.body
  );
}
