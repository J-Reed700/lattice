import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { DEFAULT_SPLIT_RATIO, useSplitPaneStore } from '@/features/workspace';

import { TooltipProvider } from '../../ui/tooltip';
import { Layout } from '../Layout';

const workspaceMocks = vi.hoisted(() => ({
  openInNewWindow: vi.fn().mockResolvedValue({ ok: true, mode: 'web', route: '/home' }),
}));

vi.mock('@/features/workspace/services/windowLauncher', () => ({
  openInNewWindow: (...args: unknown[]) => workspaceMocks.openInNewWindow(...args),
}));

vi.mock('@/features/model/components/Downloads/DownloadsDrawer', () => ({ DownloadsDrawer: () => null }));
vi.mock('@/features/model/components/Downloads/DrawerTrigger', () => ({ DrawerTrigger: () => null }));
vi.mock('@/features/model/components/Downloads/HeaderDownloadsIndicator', () => ({
  HeaderDownloadsIndicator: () => null,
}));
vi.mock('@/features/files/components/IndexingStatus/IndexingStatusRail', () => ({ IndexingStatusRail: () => null }));
vi.mock('@/features/iris/components/Iris', () => ({ Iris: () => null }));
vi.mock('../RailSpacesSection', () => ({ RailSpacesSection: () => null }));

// The rail renders `null` under the mock above (and on a real idle vault), so
// this list is still the complete set of buttons Layout puts in the nav.
const NAV_LABELS = ['Home', 'Search', 'Library', 'Journal', 'Chat', 'References', 'Explorer', 'Studio', 'Review', 'Import', 'Settings', 'Collapse sidebar'];

describe('Layout', () => {
  let user: ReturnType<typeof userEvent.setup>;

  const renderLayout = (initialPath = '/home') =>
    render(
      <TooltipProvider>
        <MemoryRouter initialEntries={[initialPath]}>
          <Routes>
            <Route element={<Layout />}>
              <Route path="*" element={<div data-testid="outlet" />} />
            </Route>
          </Routes>
        </MemoryRouter>
      </TooltipProvider>,
    );

  beforeEach(() => {
    user = userEvent.setup();
    vi.clearAllMocks();
    localStorage.clear();
    workspaceMocks.openInNewWindow.mockResolvedValue({ ok: true, mode: 'web', route: '/home' });
    useSplitPaneStore.setState({ secondarySurface: null, splitRatio: DEFAULT_SPLIT_RATIO });
  });

  it('collapses the labeled rail on a wide window and remembers it', async () => {
    const { unmount } = renderLayout();
    const rail = () => screen.getByRole('navigation', { name: 'Main navigation' }).closest('aside')!;
    expect(rail()).toHaveClass('xl:w-[212px]');

    await user.click(screen.getByRole('button', { name: 'Collapse sidebar' }));
    expect(rail()).not.toHaveClass('xl:w-[212px]');
    expect(screen.getByRole('button', { name: 'Expand sidebar' })).toBeInTheDocument();
    expect(localStorage.getItem('layout.railCompact')).toBe('1');

    unmount();
    renderLayout();
    expect(rail()).not.toHaveClass('xl:w-[212px]');
    await user.click(screen.getByRole('button', { name: 'Expand sidebar' }));
    expect(rail()).toHaveClass('xl:w-[212px]');
  });

  it('renders every navigation item once, in rail order', () => {
    renderLayout();
    const nav = screen.getByRole('navigation', { name: 'Main navigation' });
    const buttons = Array.from(nav.querySelectorAll('button')).map((b) => b.getAttribute('aria-label'));
    expect(buttons).toEqual(NAV_LABELS);
  });

  it('has no Activity button: what is running is shown by Iris', () => {
    renderLayout();
    expect(screen.queryByRole('button', { name: /^Activity/ })).not.toBeInTheDocument();
  });

  it('marks the current route with aria-current', () => {
    renderLayout('/search');
    expect(screen.getByLabelText('Search')).toHaveAttribute('aria-current', 'page');
    expect(screen.getByLabelText('Home')).not.toHaveAttribute('aria-current');
  });

  it('maps /daily to the Journal item', () => {
    renderLayout('/daily');
    expect(screen.getByLabelText('Journal')).toHaveAttribute('aria-current', 'page');
  });

  it('marks Review while a review is open, whatever its query says', () => {
    renderLayout('/review?review=r1');
    expect(screen.getByLabelText('Review')).toHaveAttribute('aria-current', 'page');
    expect(screen.getByLabelText('Studio')).not.toHaveAttribute('aria-current');
  });

  it('navigates when an item is clicked', async () => {
    renderLayout('/home');
    await user.click(screen.getByLabelText('Library'));
    expect(screen.getByLabelText('Library')).toHaveAttribute('aria-current', 'page');
    expect(screen.getByLabelText('Home')).not.toHaveAttribute('aria-current');
  });

  it('renders the routed content', () => {
    renderLayout('/chat');
    expect(screen.getByTestId('outlet')).toBeInTheDocument();
  });

  it('styles Lattice wordmark, Find anything control, and active rail pill for Option A', () => {
    renderLayout('/home');
    const brand = screen.getByLabelText('Lattice');
    expect(brand.textContent).toBe('Lattice');
    expect(brand.querySelector('span:last-child')?.className).toContain('font-sans');
    expect(brand.querySelector('span:last-child')?.className).toContain('font-semibold');

    const paletteBtn = screen.getByRole('button', { name: 'Search and commands' });
    expect(paletteBtn.className).toContain('bg-surface');
    expect(paletteBtn.className).toContain('shadow-control');

    const homeBtn = screen.getByLabelText('Home');
    const activePill = homeBtn.querySelector('span[aria-hidden="true"]');
    expect(activePill?.className).toContain('bg-surface');
    expect(activePill?.className).toContain('shadow-sm');
    expect(activePill?.className).toContain('ring-1');
  });

  it('toggles split pane and opens current view in a new window from rail actions', async () => {
    renderLayout('/journals');

    await user.click(screen.getByRole('button', { name: 'Split pane' }));
    expect(useSplitPaneStore.getState().secondarySurface).toBe('chat');

    await user.click(screen.getByRole('button', { name: 'Open current view in new window' }));
    await waitFor(() => {
      expect(workspaceMocks.openInNewWindow).toHaveBeenCalledWith({ path: '/journals' });
    });
  });

  it('opens a context menu on nav rail items for split pane and new window actions', async () => {
    renderLayout('/home');

    fireEvent.contextMenu(screen.getByLabelText('Explorer'), { clientX: 120, clientY: 180 });
    expect(await screen.findByRole('menu', { name: 'Explorer workspace actions' })).toBeInTheDocument();

    await user.click(screen.getByRole('menuitem', { name: 'Open Explorer in New Window' }));
    await waitFor(() => {
      expect(workspaceMocks.openInNewWindow).toHaveBeenCalledWith('explorer');
    });
    expect(screen.queryByRole('menu', { name: 'Explorer workspace actions' })).not.toBeInTheDocument();

    fireEvent.contextMenu(screen.getByLabelText('Review'), { clientX: 120, clientY: 220 });
    await screen.findByRole('menu', { name: 'Review workspace actions' });
    await user.click(screen.getByRole('menuitem', { name: 'Open Review in Split Pane' }));
    expect(useSplitPaneStore.getState().secondarySurface).toBe('review');
  });
});
