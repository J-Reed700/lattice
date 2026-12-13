import { useCallback, useMemo } from 'react';

import { ArrowLeftRight, Columns2, ExternalLink, PanelRightClose } from 'lucide-react';
import { useLocation } from 'react-router';

import { isMacOS } from '@/config/shortcuts';
import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';

import {
  defaultSecondarySurface,
  getWorkspaceSurface,
  resolveSurfaceFromPathname,
  WORKSPACE_SURFACES,
  type WorkspaceSurfaceId,
} from '../model/surfaces';
import { useSplitPaneStore } from '../stores/splitPaneStore';

import type { WindowLaunchTarget } from '../services/windowLauncher';

/**
 * Registers all Split Pane & Multi-Window commands into the global Command Palette.
 * Keeps startup weight minimal by lazy-importing the window launcher on demand.
 */
export function useWorkspaceCommands(): void {
  const location = useLocation();
  const navigate = useAppNavigate();

  const secondarySurface = useSplitPaneStore((state) => state.secondarySurface);
  const openSplit = useSplitPaneStore((state) => state.openSplit);
  const closeSplit = useSplitPaneStore((state) => state.closeSplit);
  const setSecondarySurface = useSplitPaneStore((state) => state.setSecondarySurface);

  const primarySurface = resolveSurfaceFromPathname(location.pathname);

  const launchWindow = useCallback(async (target: WorkspaceSurfaceId | WindowLaunchTarget) => {
    const { openInNewWindow } = await import('../services/windowLauncher');
    const result = await openInNewWindow(target);
    if (!result.ok) {
      toast.error("Couldn't open a new window", { message: result.error });
    }
  }, []);

  const commands = useMemo<PaletteCommand[]>(() => {
    const splitShortcut = isMacOS() ? '⌘⇧\\' : 'Ctrl+Shift+\\';
    const currentRoute = `${location.pathname}${location.search}`;

    const coreCommands: PaletteCommand[] = [
      {
        id: 'workspace.splitRight',
        label: 'Split Pane Right',
        group: 'Workspace',
        icon: Columns2,
        shortcut: splitShortcut,
        keywords: ['split', 'pane', 'side by side', 'columns', 'workspace'],
        run: () => {
          openSplit(defaultSecondarySurface(location.pathname));
        },
      },
      {
        id: 'workspace.closeSplit',
        label: 'Close Split Pane',
        group: 'Workspace',
        icon: PanelRightClose,
        shortcut: splitShortcut,
        keywords: ['close', 'split', 'pane', 'single'],
        enabled: secondarySurface !== null,
        run: closeSplit,
      },
      {
        id: 'workspace.swapPanes',
        label: 'Swap Split Panes',
        group: 'Workspace',
        icon: ArrowLeftRight,
        keywords: ['swap', 'flip', 'exchange', 'split', 'panes'],
        enabled: secondarySurface !== null && primarySurface !== null,
        run: () => {
          if (!secondarySurface || !primarySurface) return;
          const nextPrimaryPath = getWorkspaceSurface(secondarySurface).path;
          setSecondarySurface(primarySurface);
          navigate(nextPrimaryPath);
        },
      },
      {
        id: 'workspace.openCurrentWindow',
        label: 'Open Current View in New Window',
        group: 'Workspace',
        icon: ExternalLink,
        keywords: ['new window', 'pop out', 'detach', 'multi-window'],
        run: () => launchWindow({ path: currentRoute }),
      },
    ];

    const splitSurfaceCommands: PaletteCommand[] = WORKSPACE_SURFACES.map((surface) => ({
      id: `workspace.split.${surface.id}`,
      label: `Open ${surface.label} in Split Pane`,
      group: 'Workspace',
      icon: Columns2,
      keywords: ['split', 'pane', 'side by side', ...surface.keywords],
      run: () => openSplit(surface.id),
    }));

    const newWindowCommands: PaletteCommand[] = WORKSPACE_SURFACES.map((surface) => ({
      id: `workspace.window.${surface.id}`,
      label: `Open ${surface.label} in New Window`,
      group: 'Workspace',
      icon: ExternalLink,
      keywords: ['window', 'new window', 'pop out', ...surface.keywords],
      run: () => launchWindow(surface.id),
    }));

    return [...coreCommands, ...splitSurfaceCommands, ...newWindowCommands];
  }, [
    closeSplit,
    launchWindow,
    location.pathname,
    location.search,
    navigate,
    openSplit,
    primarySurface,
    secondarySurface,
    setSecondarySurface,
  ]);

  useRegisterPaletteCommands(commands);
}
