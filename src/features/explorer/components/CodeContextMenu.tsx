import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';

import { Copy, GitBranch, MessageSquare } from 'lucide-react';
import { createPortal } from 'react-dom';

const MARGIN = 8;
const FALLBACK_WIDTH = 216;
const FALLBACK_HEIGHT = 128;
const ENABLED_ITEM = '[role="menuitem"]:not(:disabled)';

const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');
const COPY_SHORTCUT = isMac ? '⌘C' : 'Ctrl+C';

const ITEM =
  'flex h-8 w-full items-center gap-2 rounded-md px-2.5 text-left text-xs font-medium text-text-primary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] focus-visible:bg-[hsl(var(--text-primary)/0.07)] focus-visible:outline-hidden disabled:pointer-events-none disabled:opacity-45';

const SHORTCUT =
  'ml-auto rounded-sm bg-[hsl(var(--text-primary)/0.07)] px-1 font-mono text-xxs text-text-muted';

function clampCoordinate(value: number, size: number, viewport: number): number {
  return Math.max(MARGIN, Math.min(value, Math.max(MARGIN, viewport - size - MARGIN)));
}

function enabledItems(menu: HTMLElement): HTMLButtonElement[] {
  return Array.from(menu.querySelectorAll<HTMLButtonElement>(ENABLED_ITEM));
}

function navigationTarget(key: string, items: HTMLButtonElement[]): HTMLButtonElement | null {
  if (items.length === 0) return null;
  const current = items.findIndex((item) => item === document.activeElement);
  switch (key) {
    case 'ArrowDown':
      return items[current + 1] ?? items[0] ?? null;
    case 'ArrowUp':
      return (current > 0 ? items[current - 1] : items.at(-1)) ?? null;
    case 'Home':
      return items[0] ?? null;
    case 'End':
      return items.at(-1) ?? null;
    default:
      return null;
  }
}

export interface CodeContextMenuProps {
  /** Viewport X coordinate where the context menu was opened. */
  x: number;
  /** Viewport Y coordinate where the context menu was opened. */
  y: number;
  /** What was picked, for the menu's accessible name: "lines 4–9 of main.rs". */
  label: string;
  /** Why a tangent cannot be asked about these lines, or `null` when it can. */
  problem: string | null;
  onAskTangent: () => void;
  /** Absent where there is no chat to ask in. */
  onAskInChat?: () => void;
  onCopy: () => void;
  onClose: () => void;
}

/**
 * Right-click menu for Explorer's code view: ask a tangent, ask in chat, or copy.
 * Portaled to `document.body` and clamped inside the viewport so parent overflow
 * clipping never hides it.
 */
export function CodeContextMenu({
  x,
  y,
  label,
  problem,
  onAskTangent,
  onAskInChat,
  onCopy,
  onClose,
}: CodeContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const previousFocusRef = useRef<Element | null>(null);
  const [position, setPosition] = useState(() => ({
    left: clampCoordinate(x, FALLBACK_WIDTH, window.innerWidth),
    top: clampCoordinate(y, FALLBACK_HEIGHT, window.innerHeight),
  }));

  const restoreFocus = useCallback(() => {
    const previous = previousFocusRef.current;
    if (previous instanceof HTMLElement && previous.isConnected) {
      previous.focus();
    }
  }, []);

  // Re-clamp against the menu's measured size once mounted (or repositioned).
  useLayoutEffect(() => {
    const menu = menuRef.current;
    const rect = menu?.getBoundingClientRect();
    const width = rect && rect.width > 0 ? rect.width : FALLBACK_WIDTH;
    const height = rect && rect.height > 0 ? rect.height : FALLBACK_HEIGHT;
    const left = clampCoordinate(x, width, window.innerWidth);
    const top = clampCoordinate(y, height, window.innerHeight);
    setPosition((current) => (current.left === left && current.top === top ? current : { left, top }));
  }, [x, y]);

  // Focus the first enabled item when the menu opens.
  useEffect(() => {
    previousFocusRef.current = document.activeElement;
    const menu = menuRef.current;
    if (menu) {
      (enabledItems(menu)[0] ?? menu).focus();
    }
  }, []);

  // Dismiss on outside click, Escape, scroll, resize, or window blur.
  useEffect(() => {
    const dismissOnOutside = (event: Event) => {
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      onClose();
    };
    const dismissOnScroll = (event: Event) => {
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      onClose();
    };
    const onWindowKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      restoreFocus();
      onClose();
    };
    document.addEventListener('pointerdown', dismissOnOutside, true);
    document.addEventListener('mousedown', dismissOnOutside, true);
    document.addEventListener('scroll', dismissOnScroll, true);
    window.addEventListener('keydown', onWindowKeyDown, true);
    window.addEventListener('resize', onClose);
    window.addEventListener('blur', onClose);
    return () => {
      document.removeEventListener('pointerdown', dismissOnOutside, true);
      document.removeEventListener('mousedown', dismissOnOutside, true);
      document.removeEventListener('scroll', dismissOnScroll, true);
      window.removeEventListener('keydown', onWindowKeyDown, true);
      window.removeEventListener('resize', onClose);
      window.removeEventListener('blur', onClose);
    };
  }, [onClose, restoreFocus]);

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    event.stopPropagation();
    if (event.key === 'Escape' || event.key === 'Tab') {
      event.preventDefault();
      restoreFocus();
      onClose();
      return;
    }
    const target = navigationTarget(event.key, enabledItems(event.currentTarget));
    if (!target) return;
    event.preventDefault();
    target.focus();
  };

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      aria-label={`Actions for ${label}`}
      tabIndex={-1}
      style={{ left: position.left, top: position.top }}
      className="fixed z-100 flex min-w-52 flex-col gap-0.5 rounded-lg border border-border-default bg-surface-overlay p-1 shadow-lg focus:outline-hidden"
      onKeyDown={handleKeyDown}
      onContextMenu={(event) => event.preventDefault()}
    >
      <button
        type="button"
        role="menuitem"
        tabIndex={-1}
        className={ITEM}
        disabled={problem !== null}
        title={problem ?? 'Ask a tangent about these lines (T)'}
        onClick={onAskTangent}
      >
        <GitBranch className="h-3.5 w-3.5 shrink-0 text-accent" strokeWidth={1.75} aria-hidden="true" />
        <span>Ask a tangent</span>
        <kbd className={SHORTCUT} aria-hidden="true">T</kbd>
      </button>
      {onAskInChat && (
        <button
          type="button"
          role="menuitem"
          tabIndex={-1}
          className={ITEM}
          title="Ask about these lines in the chat beside the file"
          onClick={onAskInChat}
        >
          <MessageSquare className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
          <span>Ask in the chat</span>
        </button>
      )}
      <div role="separator" className="my-0.5 h-px bg-border-subtle" />
      <button
        type="button"
        role="menuitem"
        tabIndex={-1}
        className={ITEM}
        title={`Copy (${COPY_SHORTCUT})`}
        onClick={() => {
          restoreFocus();
          onCopy();
        }}
      >
        <Copy className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <span>Copy</span>
        <kbd className={SHORTCUT} aria-hidden="true">{COPY_SHORTCUT}</kbd>
      </button>
    </div>,
    document.body,
  );
}
