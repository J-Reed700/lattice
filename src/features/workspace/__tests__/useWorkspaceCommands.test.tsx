import { act, render, screen } from '@testing-library/react';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { matchesShortcut } from '@/config/shortcuts';
import { usePaletteCommandsStore } from '@/features/palette/stores/paletteCommandsStore';

import { useWorkspaceCommands } from '../hooks/useWorkspaceCommands';
import { DEFAULT_SPLIT_RATIO, WORKSPACE_SURFACES } from '../model/surfaces';
import { useSplitPaneStore } from '../stores/splitPaneStore';

const mocks = vi.hoisted(() => ({
  openInNewWindow: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('../services/windowLauncher', () => ({
  openInNewWindow: (...args: unknown[]) => mocks.openInNewWindow(...args),
}));

vi.mock('@/stores/toastStore', () => ({
  toast: {
    error: (...args: unknown[]) => mocks.toastError(...args),
    success: vi.fn(),
    info: vi.fn(),
  },
}));

function Harness() {
  useWorkspaceCommands();
  const location = useLocation();
  return <div data-testid="path">{location.pathname}</div>;
}

describe('useWorkspaceCommands & split shortcuts', () => {
  const renderHarness = (initialPath = '/journals') =>
    render(
      <MemoryRouter initialEntries={[initialPath]}>
        <Routes>
          <Route path="*" element={<Harness />} />
        </Routes>
      </MemoryRouter>,
    );

  beforeEach(() => {
    mocks.openInNewWindow.mockReset();
    mocks.toastError.mockReset();
    usePaletteCommandsStore.setState({ commands: new Map() });
    useSplitPaneStore.setState({
      secondarySurface: null,
      splitRatio: DEFAULT_SPLIT_RATIO,
    });
  });

  it('registers split pane and new window commands in the command palette store', () => {
    renderHarness('/journals');
    const commands = usePaletteCommandsStore.getState().commands;

    expect(commands.get('workspace.splitRight')?.label).toBe('Split Pane Right');
    expect(commands.get('workspace.closeSplit')?.enabled).toBe(false);
    expect(commands.get('workspace.swapPanes')?.enabled).toBe(false);
    expect(commands.get('workspace.openCurrentWindow')?.label).toBe('Open Current View in New Window');

    for (const surface of WORKSPACE_SURFACES) {
      expect(commands.get(`workspace.split.${surface.id}`)?.label).toBe(
        `Open ${surface.label} in Split Pane`,
      );
      expect(commands.get(`workspace.window.${surface.id}`)?.label).toBe(
        `Open ${surface.label} in New Window`,
      );
    }
  });

  it('executes Split Pane Right, Open Surface in Split Pane, Swap, Close, and Open in New Window', async () => {
    mocks.openInNewWindow.mockResolvedValue({ ok: true, mode: 'web', route: '/studio' });
    renderHarness('/journals');

    act(() => {
      void usePaletteCommandsStore.getState().commands.get('workspace.splitRight')?.run();
    });
    expect(useSplitPaneStore.getState().secondarySurface).toBe('chat');
    expect(usePaletteCommandsStore.getState().commands.get('workspace.closeSplit')?.enabled).toBe(true);
    expect(usePaletteCommandsStore.getState().commands.get('workspace.swapPanes')?.enabled).toBe(true);

    act(() => {
      void usePaletteCommandsStore.getState().commands.get('workspace.split.review')?.run();
    });
    expect(useSplitPaneStore.getState().secondarySurface).toBe('review');

    act(() => {
      void usePaletteCommandsStore.getState().commands.get('workspace.swapPanes')?.run();
    });
    expect(screen.getByTestId('path')).toHaveTextContent('/review');
    expect(useSplitPaneStore.getState().secondarySurface).toBe('journals');

    act(() => {
      void usePaletteCommandsStore.getState().commands.get('workspace.closeSplit')?.run();
    });
    expect(useSplitPaneStore.getState().secondarySurface).toBeNull();

    await act(async () => {
      await usePaletteCommandsStore.getState().commands.get('workspace.window.studio')?.run();
    });
    expect(mocks.openInNewWindow).toHaveBeenCalledWith('studio');
  });

  it('matches Mod+Shift+\\ across physical Backslash code and shifted pipe key', () => {
    const isMac = navigator.platform.toUpperCase().includes('MAC');
    const modInit = isMac ? { metaKey: true } : { ctrlKey: true };

    const realKeyboardEvent = new KeyboardEvent('keydown', {
      ...modInit,
      shiftKey: true,
      key: '|',
      code: 'Backslash',
    });
    expect(matchesShortcut(realKeyboardEvent, 'Mod+Shift+\\')).toBe(true);

    const syntheticBackslashEvent = new KeyboardEvent('keydown', {
      ...modInit,
      shiftKey: true,
      key: '\\',
    });
    expect(matchesShortcut(syntheticBackslashEvent, 'Mod+Shift+\\')).toBe(true);

    // Must NOT collide with plain Mod+\ (sidebar toggle in Chat/Explorer/Review).
    const plainBackslashEvent = new KeyboardEvent('keydown', {
      ...modInit,
      shiftKey: false,
      key: '\\',
      code: 'Backslash',
    });
    expect(matchesShortcut(plainBackslashEvent, 'Mod+Shift+\\')).toBe(false);
  });
});
