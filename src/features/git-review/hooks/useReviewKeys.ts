import { useEffect, useEffectEvent, useRef, type RefObject } from 'react';

import {
  CHORD_WINDOW_MS,
  matchReviewKey,
  REPEATING_ACTIONS,
  type ReviewAction,
  type ReviewActionHandlers,
} from '../model/keymap';

/** What the page needs of the column strip: to hand it the strip's keys. */
interface KeyedStrip {
  handle: (action: ReviewAction) => boolean;
}

/** Inputs that take no typing: a checkbox in a column's header must not silence the keys. */
const TEXT_INPUT = [
  'input',
  ...['checkbox', 'radio', 'button', 'submit', 'reset', 'image'].map((type) => `:not([type="${type}"])`),
].join('');

/**
 * Controls that read keys themselves: a press there is theirs. CodeMirror's
 * read-only content is not one of them, so a focused column still gets keys.
 */
const READS_ITS_OWN_KEYS = [
  TEXT_INPUT,
  'textarea',
  'select',
  '[contenteditable]:not([contenteditable="false"])',
  '[role="combobox"]',
  '[role="listbox"]',
  '[role="menu"]',
  '[role="tablist"]',
  '[role="slider"]',
  '[role="dialog"]',
  '[role="alertdialog"]',
].join(', ');

export const readsItsOwnKeys = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest(READS_ITS_OWN_KEYS) !== null;

/**
 * A code editor being typed in (Edit mode) reads its own keys, but a command chord pressed there is not text: ⌘E
 * and ⌘\ still reach the page, and the editor's own keys (⌘S, ⌘F) have already been taken by it.
 */
const CODE_EDITOR = '.cm-content';

const keptFromThePage = (event: KeyboardEvent): boolean => {
  const { target } = event;
  const own = target instanceof Element ? target.closest(READS_ITS_OWN_KEYS) : null;
  if (own === null) return false;
  // Only the editor's own text passes a chord on. A comment or a card is drawn inside the editor, under a line, and
  // a chord pressed in its field is that field's.
  return !((event.metaKey || event.ctrlKey) && own.matches(CODE_EDITOR));
};

interface UseReviewKeysOptions {
  /** Off while there is no review to read. */
  enabled: boolean;
  stripRef: RefObject<KeyedStrip | null>;
  /** The page's own actions; every other action goes to the strip. */
  handlers: ReviewActionHandlers;
}

/**
 * The page's key listener (design §12.8). A key that names a page action runs
 * its handler here; any other goes to the column strip, which says whether it
 * took it. Presses inside a field, a menu, a dialog or another control that
 * reads keys are left alone, so typing never moves a column.
 */
export function useReviewKeys({ enabled, stripRef, handlers }: UseReviewKeysOptions): void {
  const pending = useRef<string | null>(null);
  const lapse = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || event.isComposing || keptFromThePage(event)) return;
    const match = matchReviewKey(event, pending.current);
    // A held key repeats: scrolling should, a toggle that fires again and again is a mistake.
    if (event.repeat && !(match.action && REPEATING_ACTIONS.has(match.action))) return;
    clearTimeout(lapse.current);
    pending.current = match.pending;
    if (match.pending !== null) {
      lapse.current = setTimeout(() => {
        pending.current = null;
      }, CHORD_WINDOW_MS);
    }
    if (!match.action) return;
    const own = handlers[match.action];
    if (own) {
      own();
      event.preventDefault();
    } else if (stripRef.current?.handle(match.action)) {
      event.preventDefault();
    }
  });

  useEffect(() => {
    if (!enabled) return;
    const listener = (event: KeyboardEvent) => onKeyDown(event);
    window.addEventListener('keydown', listener);
    return () => {
      window.removeEventListener('keydown', listener);
      clearTimeout(lapse.current);
      pending.current = null;
    };
  }, [enabled]);
}
