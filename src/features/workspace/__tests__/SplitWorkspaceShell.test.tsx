import { lazy } from 'react';

import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';

import { SplitWorkspaceShell } from '../components/SplitWorkspaceShell';
import { DEFAULT_SPLIT_RATIO, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO } from '../model/surfaces';
import { SPLIT_RATIO_STORAGE_KEY, useSplitPaneStore } from '../stores/splitPaneStore';

const mocks = vi.hoisted(() => ({
  openInNewWindow: vi.fn(),
  toastError: vi.fn(),
  shouldThrowInCompare: false,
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

// Keep secondary surfaces lightweight and deterministic while exercising React.lazy + Suspense.
vi.mock('../components/surfaceRegistry', async () => {
  const icons = await import('lucide-react');
  const makeLazy = (label: string, throwCheck?: () => boolean) =>
    lazy(async () => ({
      default: function MockSurface() {
        if (throwCheck?.()) {
          throw new Error(`${label} exploded`);
        }
        return <div data-testid={`mock-surface-${label.toLowerCase()}`}>{label} surface</div>;
      },
    }));

  return {
    WORKSPACE_SURFACE_REGISTRY: {
      home: { id: 'home', icon: icons.Home, Component: makeLazy('Home') },
      search: { id: 'search', icon: icons.Search, Component: makeLazy('Search') },
      files: { id: 'files', icon: icons.LibraryBig, Component: makeLazy('Files') },
      journals: { id: 'journals', icon: icons.NotebookPen, Component: makeLazy('Journals') },
      chat: { id: 'chat', icon: icons.MessageCircle, Component: makeLazy('Chat') },
      references: { id: 'references', icon: icons.Bookmark, Component: makeLazy('References') },
      explorer: { id: 'explorer', icon: icons.FolderTree, Component: makeLazy('Explorer') },
      studio: { id: 'studio', icon: icons.BookOpenCheck, Component: makeLazy('Studio') },
      review: { id: 'review', icon: icons.GitCompareArrows, Component: makeLazy('Review') },
      compare: {
        id: 'compare',
        icon: icons.Columns3,
        Component: makeLazy('Compare', () => mocks.shouldThrowInCompare),
      },
    },
  };
});

function PrimaryRouteEcho() {
  const location = useLocation();
  return <div data-testid="primary-route">{location.pathname}</div>;
}

describe('SplitWorkspaceShell', () => {
  let user: ReturnType<typeof userEvent.setup>;

  const renderShell = (initialPath = '/journals') =>
    render(
      <TooltipProvider>
        <MemoryRouter initialEntries={[initialPath]}>
          <SplitWorkspaceShell>
            <Routes>
              <Route path="*" element={<PrimaryRouteEcho />} />
            </Routes>
          </SplitWorkspaceShell>
        </MemoryRouter>
      </TooltipProvider>,
    );

  beforeEach(() => {
    user = userEvent.setup();
    localStorage.clear();
    mocks.shouldThrowInCompare = false;
    mocks.openInNewWindow.mockReset();
    mocks.toastError.mockReset();
    useSplitPaneStore.setState({
      secondarySurface: null,
      splitRatio: DEFAULT_SPLIT_RATIO,
    });
  });

  it('renders single-pane layout with no divider or secondary pane when split is closed', () => {
    renderShell('/journals');
    expect(screen.getByTestId('primary-route')).toHaveTextContent('/journals');
    expect(screen.queryByTestId('workspace-split-divider')).not.toBeInTheDocument();
    expect(screen.queryByTestId('workspace-secondary-pane')).not.toBeInTheDocument();
  });

  it('renders secondary surface, allows switching surfaces, and closes cleanly', async () => {
    useSplitPaneStore.getState().openSplit('chat');
    renderShell('/journals');

    expect(await screen.findByTestId('mock-surface-chat')).toBeInTheDocument();
    expect(screen.getByTestId('workspace-secondary-pane')).toHaveAttribute('data-surface', 'chat');

    await user.click(screen.getByRole('button', { name: 'Switch split pane surface (Chat)' }));
    await user.click(screen.getByRole('menuitem', { name: 'Explorer' }));

    expect(await screen.findByTestId('mock-surface-explorer')).toBeInTheDocument();
    expect(screen.getByTestId('workspace-secondary-pane')).toHaveAttribute('data-surface', 'explorer');

    await user.click(screen.getByRole('button', { name: 'Close split pane' }));
    expect(screen.queryByTestId('workspace-secondary-pane')).not.toBeInTheDocument();
  });

  it('swaps primary route and secondary surface, and disables swap on non-splittable routes', async () => {
    useSplitPaneStore.getState().openSplit('review');
    const { unmount } = renderShell('/journals');

    expect(await screen.findByTestId('mock-surface-review')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Swap split panes' }));

    expect(screen.getByTestId('primary-route')).toHaveTextContent('/review');
    expect(await screen.findByTestId('mock-surface-journals')).toBeInTheDocument();
    expect(useSplitPaneStore.getState().secondarySurface).toBe('journals');

    unmount();
    useSplitPaneStore.getState().openSplit('chat');
    renderShell('/settings');
    expect(screen.getByRole('button', { name: 'Swap split panes' })).toBeDisabled();
  });

  it('pops out secondary surface to a new window and closes split pane only on success', async () => {
    mocks.openInNewWindow.mockResolvedValueOnce({ ok: true, mode: 'tauri', label: 'workspace-chat-1', route: '/chat' });
    useSplitPaneStore.getState().openSplit('chat');
    renderShell('/explorer');

    await screen.findByTestId('mock-surface-chat');
    await user.click(screen.getByRole('button', { name: 'Open in new window' }));

    expect(mocks.openInNewWindow).toHaveBeenCalledWith('chat');
    await waitFor(() => {
      expect(screen.queryByTestId('workspace-secondary-pane')).not.toBeInTheDocument();
    });

    mocks.openInNewWindow.mockResolvedValueOnce({
      ok: false,
      mode: 'web',
      route: '/studio',
      error: 'Blocked',
    });
    act(() => {
      useSplitPaneStore.getState().openSplit('studio');
    });
    await screen.findByTestId('mock-surface-studio');
    await user.click(screen.getByRole('button', { name: 'Open in new window' }));

    await waitFor(() => {
      expect(mocks.toastError).toHaveBeenCalledWith("Couldn't open a new window", { message: 'Blocked' });
    });
    expect(screen.getByTestId('workspace-secondary-pane')).toBeInTheDocument();
  });

  it('resizes via pointer drag and keyboard, clamps bounds, and resets 50/50 on double-click', async () => {
    useSplitPaneStore.getState().openSplit('chat');
    renderShell('/journals');
    await screen.findByTestId('mock-surface-chat');

    const shell = screen.getByTestId('workspace-shell');
    vi.spyOn(shell, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      right: 1000,
      bottom: 800,
      width: 1000,
      height: 800,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    const divider = screen.getByTestId('workspace-split-divider');
    fireEvent.pointerDown(divider, { button: 0, pointerId: 1, clientX: 500 });
    fireEvent.pointerMove(divider, { pointerId: 1, clientX: 650 });
    fireEvent.pointerUp(divider, { pointerId: 1, clientX: 650 });

    expect(useSplitPaneStore.getState().splitRatio).toBe(0.65);
    expect(localStorage.getItem(SPLIT_RATIO_STORAGE_KEY)).toBe('0.65');
    expect(divider).toHaveAttribute('aria-valuenow', '65');

    // Drag past upper bound clamps to MAX_SPLIT_RATIO.
    fireEvent.pointerDown(divider, { button: 0, pointerId: 2, clientX: 650 });
    fireEvent.pointerMove(divider, { pointerId: 2, clientX: 980 });
    fireEvent.pointerUp(divider, { pointerId: 2, clientX: 980 });
    expect(useSplitPaneStore.getState().splitRatio).toBe(MAX_SPLIT_RATIO);

    // Double-click resets back to 50/50.
    fireEvent.doubleClick(divider);
    expect(useSplitPaneStore.getState().splitRatio).toBe(DEFAULT_SPLIT_RATIO);

    // Keyboard adjustments and bounds.
    fireEvent.keyDown(divider, { key: 'Home' });
    expect(useSplitPaneStore.getState().splitRatio).toBe(MIN_SPLIT_RATIO);
    fireEvent.keyDown(divider, { key: 'ArrowRight', shiftKey: true });
    expect(useSplitPaneStore.getState().splitRatio).toBe(0.3);
    fireEvent.keyDown(divider, { key: 'Enter' });
    expect(useSplitPaneStore.getState().splitRatio).toBe(DEFAULT_SPLIT_RATIO);
  });

  it('isolates errors inside the secondary pane and recovers when switching surfaces', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    mocks.shouldThrowInCompare = true;
    useSplitPaneStore.getState().openSplit('compare');
    renderShell('/journals');

    expect(screen.getByTestId('primary-route')).toHaveTextContent('/journals');
    await waitFor(() => {
      expect(screen.getByText("Couldn't load Compare.")).toBeInTheDocument();
      expect(screen.getByText('Compare exploded')).toBeInTheDocument();
    });

    // Switch away to a healthy surface — ErrorBoundary resets via resetKeys.
    await user.click(screen.getByRole('button', { name: 'Switch split pane surface (Compare)' }));
    await user.click(screen.getByRole('menuitem', { name: 'Chat' }));
    expect(await screen.findByTestId('mock-surface-chat')).toBeInTheDocument();

    consoleError.mockRestore();
  });
});
