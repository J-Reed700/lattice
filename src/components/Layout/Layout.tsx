import { lazy, Suspense, useCallback, useEffect, useState, type MouseEvent, type ReactNode } from 'react';

import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import {
  Bookmark,
  BookOpenCheck,
  Columns2,
  Command,
  ExternalLink,
  FolderTree,
  GitCompareArrows,
  Home,
  Layers3,
  LibraryBig,
  MessageCircle,
  NotebookPen,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Settings,
} from 'lucide-react';
import { Outlet, useLocation } from 'react-router';

import { isMacOS } from '@/config/shortcuts';
import { IndexingStatusRail } from '@/features/files/components/IndexingStatus/IndexingStatusRail';
import { Iris } from '@/features/iris/components/Iris';
import { DownloadsDrawer } from '@/features/model/components/Downloads/DownloadsDrawer';
import { DrawerTrigger } from '@/features/model/components/Downloads/DrawerTrigger';
import { HeaderDownloadsIndicator } from '@/features/model/components/Downloads/HeaderDownloadsIndicator';
import { OPEN_PALETTE_EVENT } from '@/features/palette/hooks/useCommandPalette';
import type { NavItemContextMenuState } from '@/features/workspace/components/NavItemContextMenu';
import { SplitWorkspaceShell } from '@/features/workspace/components/SplitWorkspaceShell';
import { isWorkspaceSurfaceId, type WorkspaceSurfaceId } from '@/features/workspace/model/surfaces';
import { useSplitPaneStore } from '@/features/workspace/stores/splitPaneStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { RailSpacesSection } from './RailSpacesSection';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/tooltip';

const NavItemContextMenu = lazy(() =>
  import('@/features/workspace/components/NavItemContextMenu').then((m) => ({
    default: m.NavItemContextMenu,
  })),
);

/**
 * Layout — labeled navigation on wide windows, compact rail on smaller ones,
 * or always compact when the reader collapses it.
 *
 * The rail lists the app's surfaces in the same order as their ⌘-number
 * shortcuts so the two never disagree. Desktop only: the Tauri window has an
 * 800px minimum width, so there is no mobile breakpoint to serve.
 */

const COMPACT_KEY = 'layout.railCompact';

function readCompact(): boolean {
  try {
    return localStorage.getItem(COMPACT_KEY) === '1';
  } catch {
    return false;
  }
}

function writeCompact(value: boolean): void {
  try {
    localStorage.setItem(COMPACT_KEY, value ? '1' : '0');
  } catch {
    // Preference only.
  }
}

type View = 'home' | 'search' | 'files' | 'journals' | 'chat' | 'references' | 'explorer' | 'studio' | 'review' | 'ingest' | 'settings';

interface NavItem {
  view: View;
  label: string;
  shortcut: string;
  icon: ReactNode;
}

const ICON_CLASS = 'h-4 w-4 shrink-0';
const STROKE = 1.6;

const PRIMARY_NAV: NavItem[] = [
  { view: 'home', label: 'Home', shortcut: '⌘0', icon: <Home className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'search', label: 'Search', shortcut: '⌘1', icon: <Search className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'files', label: 'Library', shortcut: '⌘2', icon: <LibraryBig className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'journals', label: 'Journal', shortcut: '⌘3', icon: <NotebookPen className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'chat', label: 'Chat', shortcut: '⌘4', icon: <MessageCircle className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'references', label: 'References', shortcut: '⌘5', icon: <Bookmark className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'explorer', label: 'Explorer', shortcut: '⌘6', icon: <FolderTree className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'studio', label: 'Studio', shortcut: '⌘7', icon: <BookOpenCheck className={ICON_CLASS} strokeWidth={STROKE} /> },
  { view: 'review', label: 'Review', shortcut: '⌘8', icon: <GitCompareArrows className={ICON_CLASS} strokeWidth={STROKE} /> },
];

const IMPORT_NAV: NavItem = {
  view: 'ingest',
  label: 'Import',
  shortcut: '⌘I',
  icon: <Plus className={ICON_CLASS} strokeWidth={STROKE} />,
};

const SETTINGS_NAV: NavItem = {
  view: 'settings',
  label: 'Settings',
  shortcut: '⌘,',
  icon: <Settings className={ICON_CLASS} strokeWidth={STROKE} />,
};

function resolveActiveView(pathname: string): View {
  const first = pathname.split('/').filter(Boolean)[0] ?? 'home';
  if (first === 'daily') return 'journals';
  return (first as View) || 'home';
}

interface NavButtonProps {
  item: NavItem;
  isActive: boolean;
  onClick: () => void;
  onContextMenu?: (event: MouseEvent<HTMLButtonElement>) => void;
  /** Kept to the icon rail on a wide window too. */
  compact: boolean;
}

function NavButton({ item, isActive, onClick, onContextMenu, compact }: NavButtonProps) {
  const reduceMotion = useReducedMotion();
  return (
    <Tooltip delayDuration={500}>
      <TooltipTrigger asChild>
        <button
          type="button"
          onClick={onClick}
          onContextMenu={onContextMenu}
          aria-label={item.label}
          aria-current={isActive ? 'page' : undefined}
          className={cn(
            'group relative flex h-8 w-full items-center justify-center gap-2.5 rounded-lg px-2.5 transition-colors duration-fast',
            !compact && 'xl:justify-start',
            'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
            isActive ? 'text-text-primary' : 'text-text-tertiary hover:text-text-primary',
          )}
        >
          {/* One pill, shared by every item: it travels to the route you pick. */}
          {isActive ? (
            <motion.span
              layoutId="rail-active"
              aria-hidden="true"
              transition={reduceMotion ? { duration: 0 } : { type: 'spring', visualDuration: 0.22, bounce: 0.12 }}
              className="absolute inset-0 rounded-lg bg-surface shadow-sm ring-1 ring-border-subtle dark:bg-surface-overlay"
            />
          ) : (
            <span aria-hidden="true" className="row-hover absolute inset-0 rounded-lg" />
          )}
          <span className={cn('relative flex', isActive && 'text-accent')}>{item.icon}</span>
          <span className={cn('relative hidden text-ui', !compact && 'xl:block', isActive && 'font-semibold')}>{item.label}</span>
          <kbd aria-hidden="true" className={cn('relative ml-auto hidden font-sans text-[11px] tabular-nums text-text-muted opacity-0 transition-opacity duration-fast group-hover:opacity-100 group-focus-visible:opacity-100', !compact && 'xl:block')}>{item.shortcut}</kbd>
        </button>
      </TooltipTrigger>
      <TooltipContent side="right" sideOffset={10} className={compact ? undefined : 'xl:hidden'}>
        <span className="flex items-center gap-2">
          <span>{item.label}</span>
          <kbd className="kbd">{item.shortcut}</kbd>
        </span>
      </TooltipContent>
    </Tooltip>
  );
}

export function Layout() {
  const navigate = useAppNavigate();
  const location = useLocation();
  const activeView = resolveActiveView(location.pathname);

  const go = (view: View) => navigate(`/${view}`);
  const [compact, setCompact] = useState(readCompact);
  useEffect(() => writeCompact(compact), [compact]);
  /** Classes for the labeled rail, dropped while it is collapsed. */
  const wide = (classes: string) => (compact ? null : classes);

  const splitOpen = useSplitPaneStore((state) => state.secondarySurface !== null);
  const openSplit = useSplitPaneStore((state) => state.openSplit);
  const toggleSplit = useSplitPaneStore((state) => state.toggleSplit);
  const [contextMenu, setContextMenu] = useState<NavItemContextMenuState | null>(null);
  const splitShortcutLabel = isMacOS() ? '⌘⇧\\' : 'Ctrl+Shift+\\';

  const handleOpenSurfaceWindow = useCallback((surface: WorkspaceSurfaceId) => {
    void import('@/features/workspace/services/windowLauncher')
      .then(({ openInNewWindow }) => openInNewWindow(surface))
      .then((result) => {
        if (!result.ok) {
          toast.error("Couldn't open a new window", { message: result.error });
        }
      });
  }, []);

  const handleOpenCurrentWindow = useCallback(() => {
    const route = `${location.pathname}${location.search}`;
    void import('@/features/workspace/services/windowLauncher')
      .then(({ openInNewWindow }) => openInNewWindow({ path: route }))
      .then((result) => {
        if (!result.ok) {
          toast.error("Couldn't open a new window", { message: result.error });
        }
      });
  }, [location.pathname, location.search]);

  const handleNavContextMenu = useCallback((view: View) => (event: MouseEvent<HTMLButtonElement>) => {
    if (!isWorkspaceSurfaceId(view)) return;
    event.preventDefault();
    setContextMenu({ surface: view, x: event.clientX, y: event.clientY });
  }, []);

  return (
    <div className="flex h-screen min-h-0 bg-chrome">
      {/* The rail is window chrome: dim, quiet, and draggable where it is empty. */}
      <aside
        data-tauri-drag-region
        className={cn('flex w-[60px] shrink-0 flex-col px-2 pb-2.5 pt-[calc(var(--titlebar-inset)+12px)]', wide('xl:w-[212px] xl:px-2.5'))}
      >
        <div data-tauri-drag-region className={cn('mb-3 flex h-8 items-center justify-center gap-2.5', wide('xl:justify-start xl:px-2'))} aria-label="Lattice">
          <span className="pointer-events-none flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-[7px] bg-accent-muted ring-1 ring-accent/15">
            <Layers3 className="h-3.5 w-3.5 text-accent" strokeWidth={1.75} />
          </span>
          <span className={cn('pointer-events-none hidden font-sans text-[15.5px] font-semibold tracking-[-0.025em] text-text-primary', wide('xl:block'))}>Lattice</span>
        </div>

        <button
          type="button"
          onClick={() => window.dispatchEvent(new Event(OPEN_PALETTE_EVENT))}
          aria-label="Search and commands"
          className={cn(
            'pressable mb-2 flex h-8 w-full items-center justify-center gap-2 rounded-lg border border-border-subtle bg-surface px-2.5 text-text-tertiary shadow-control transition-[background-color,border-color,color,box-shadow,scale] duration-fast hover:border-border-default hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
            wide('xl:justify-start'),
          )}
        >
          <Command className={cn('h-3.5 w-3.5 shrink-0', wide('xl:hidden'))} strokeWidth={STROKE} />
          <Search className={cn('hidden h-3.5 w-3.5 shrink-0', wide('xl:block'))} strokeWidth={STROKE} />
          <span className={cn('hidden text-ui', wide('xl:block'))}>Find anything</span>
          <kbd className={cn('kbd ml-auto hidden', wide('xl:inline-flex'))}>⌘K</kbd>
        </button>

        {/* Workspace quick actions: toggle split pane or pop current view into a new window. */}
        <div className={cn('mb-2.5 flex flex-col gap-1', wide('xl:flex-row'))}>
          <Tooltip delayDuration={500}>
            <TooltipTrigger asChild>
              <button
                type="button"
                onClick={() => toggleSplit(location.pathname)}
                aria-label={splitOpen ? 'Close split pane' : 'Split pane'}
                aria-pressed={splitOpen}
                className={cn(
                  'flex h-7 flex-1 items-center justify-center gap-1.5 rounded-lg border px-2 text-xs transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  splitOpen
                    ? 'border-accent/40 bg-accent-muted text-accent'
                    : 'border-border-subtle bg-surface/70 text-text-tertiary hover:border-border-default hover:text-text-primary',
                )}
              >
                <Columns2 className="h-3.5 w-3.5 shrink-0" strokeWidth={STROKE} aria-hidden="true" />
                <span className={cn('hidden truncate', wide('xl:inline'))}>Split</span>
              </button>
            </TooltipTrigger>
            <TooltipContent side="right" sideOffset={10}>
              <span className="flex items-center gap-2">
                <span>{splitOpen ? 'Close split pane' : 'Split pane'}</span>
                <kbd className="kbd">{splitShortcutLabel}</kbd>
              </span>
            </TooltipContent>
          </Tooltip>

          <Tooltip delayDuration={500}>
            <TooltipTrigger asChild>
              <button
                type="button"
                onClick={handleOpenCurrentWindow}
                aria-label="Open current view in new window"
                className="flex h-7 flex-1 items-center justify-center gap-1.5 rounded-lg border border-border-subtle bg-surface/70 px-2 text-xs text-text-tertiary transition-colors duration-fast hover:border-border-default hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              >
                <ExternalLink className="h-3.5 w-3.5 shrink-0" strokeWidth={STROKE} aria-hidden="true" />
                <span className={cn('hidden truncate', wide('xl:inline'))}>Window</span>
              </button>
            </TooltipTrigger>
            <TooltipContent side="right" sideOffset={10}>
              Open current view in new window
            </TooltipContent>
          </Tooltip>
        </div>

        <nav aria-label="Main navigation" className="flex min-h-0 flex-1 flex-col">
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <div className="flex w-full flex-col gap-px">
              {PRIMARY_NAV.map((item) => (
                <NavButton
                  key={item.view}
                  item={item}
                  isActive={activeView === item.view}
                  onClick={handleAsyncEvent(() => go(item.view))}
                  onContextMenu={handleNavContextMenu(item.view)}
                  compact={compact}
                />
              ))}
            </div>

            <div className="mx-2 my-2.5 h-px shrink-0 bg-border-subtle" aria-hidden="true" />

            <NavButton item={IMPORT_NAV} isActive={activeView === IMPORT_NAV.view} onClick={handleAsyncEvent(() => go(IMPORT_NAV.view))} compact={compact} />

            <div className="mx-2 my-2.5 h-px shrink-0 bg-border-subtle" aria-hidden="true" />

            <RailSpacesSection compact={compact} isOnChat={activeView === 'chat'} />

            <div data-tauri-drag-region className="min-h-4 flex-1" />
          </div>

          <div className="flex w-full shrink-0 flex-col items-center gap-px border-t border-border-subtle/70 pt-2">
            <Iris compact={compact} />
            <IndexingStatusRail />
            <HeaderDownloadsIndicator />
            <NavButton item={SETTINGS_NAV} isActive={activeView === SETTINGS_NAV.view} onClick={handleAsyncEvent(() => go(SETTINGS_NAV.view))} compact={compact} />
            {/* Only a wide window has a labeled rail to collapse. */}
            <Tooltip delayDuration={500}>
              <TooltipTrigger asChild>
                <button
                  type="button"
                  onClick={() => setCompact((value) => !value)}
                  aria-label={compact ? 'Expand sidebar' : 'Collapse sidebar'}
                  className={cn(
                    'group relative hidden h-8 w-full items-center justify-center gap-2.5 rounded-lg px-2.5 text-text-tertiary transition-colors duration-fast hover:text-text-primary xl:flex',
                    'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                    wide('xl:justify-start'),
                  )}
                >
                  <span aria-hidden="true" className="row-hover absolute inset-0 rounded-lg" />
                  {compact ? (
                    <PanelLeftOpen className={cn('relative', ICON_CLASS)} strokeWidth={STROKE} />
                  ) : (
                    <PanelLeftClose className={cn('relative', ICON_CLASS)} strokeWidth={STROKE} />
                  )}
                  <span className={cn('relative hidden text-ui', wide('xl:block'))}>Collapse</span>
                </button>
              </TooltipTrigger>
              <TooltipContent side="right" sideOffset={10} className={compact ? undefined : 'xl:hidden'}>
                Expand sidebar
              </TooltipContent>
            </Tooltip>
          </div>
        </nav>
      </aside>

      {/* The page: one lit sheet (or side-by-side split panes) set into the chrome. */}
      <SplitWorkspaceShell>
        <AnimatePresence mode="wait" initial={false}>
          <Outlet key={location.pathname} />
        </AnimatePresence>
      </SplitWorkspaceShell>

      {contextMenu && (
        <Suspense fallback={null}>
          <NavItemContextMenu
            menu={contextMenu}
            onClose={() => setContextMenu(null)}
            onOpenInSplit={openSplit}
            onOpenInNewWindow={handleOpenSurfaceWindow}
          />
        </Suspense>
      )}

      {/* Downloads UI. The single IPC listener lives in App.tsx; these only read the store. */}
      <DrawerTrigger />
      <DownloadsDrawer />
    </div>
  );
}
