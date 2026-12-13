import { useEffect, useRef } from 'react';

import { Columns2, ExternalLink } from 'lucide-react';

import { getWorkspaceSurface, type WorkspaceSurfaceId } from '../model/surfaces';

export interface NavItemContextMenuState {
  surface: WorkspaceSurfaceId;
  x: number;
  y: number;
}

export interface NavItemContextMenuProps {
  menu: NavItemContextMenuState | null;
  onClose: () => void;
  onOpenInSplit: (surface: WorkspaceSurfaceId) => void;
  onOpenInNewWindow: (surface: WorkspaceSurfaceId) => void;
}

const MENU_WIDTH = 208;
const MENU_HEIGHT = 84;
const VIEWPORT_MARGIN = 8;

const ITEM_CLASS =
  'flex h-8 w-full items-center gap-2 rounded-lg px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:bg-surface-raised focus-visible:outline-hidden';

/**
 * Floating context menu for nav rail items allowing instant split-pane or
 * multi-window opening without adding clutter to the rail itself.
 */
export function NavItemContextMenu({
  menu,
  onClose,
  onOpenInSplit,
  onOpenInNewWindow,
}: NavItemContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!menu) return;
    menuRef.current?.querySelector<HTMLButtonElement>('button')?.focus();

    const handlePointerDown = (event: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) {
        onClose();
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };

    window.addEventListener('pointerdown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [menu, onClose]);

  if (!menu) return null;

  const meta = getWorkspaceSurface(menu.surface);
  const maxX = typeof window !== 'undefined' ? window.innerWidth - MENU_WIDTH - VIEWPORT_MARGIN : menu.x;
  const maxY = typeof window !== 'undefined' ? window.innerHeight - MENU_HEIGHT - VIEWPORT_MARGIN : menu.y;
  const left = Math.max(VIEWPORT_MARGIN, Math.min(menu.x, maxX));
  const top = Math.max(VIEWPORT_MARGIN, Math.min(menu.y, maxY));

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={`${meta.label} workspace actions`}
      style={{ left, top }}
      className="fixed z-50 flex w-52 flex-col gap-0.5 rounded-xl border border-border-default bg-surface-overlay p-1 shadow-lg"
    >
      <button
        type="button"
        role="menuitem"
        className={ITEM_CLASS}
        onClick={() => {
          onOpenInSplit(menu.surface);
          onClose();
        }}
      >
        <Columns2 className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <span className="truncate">Open {meta.label} in Split Pane</span>
      </button>
      <button
        type="button"
        role="menuitem"
        className={ITEM_CLASS}
        onClick={() => {
          onOpenInNewWindow(menu.surface);
          onClose();
        }}
      >
        <ExternalLink className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <span className="truncate">Open {meta.label} in New Window</span>
      </button>
    </div>
  );
}
