import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '../../ui/tooltip';
import { Layout } from '../Layout';

vi.mock('@/features/model/components/Downloads/DownloadsDrawerOnDemand', () => ({ DownloadsDrawerOnDemand: () => null }));
vi.mock('@/features/model/components/Downloads/HeaderDownloadsIndicator', () => ({
  HeaderDownloadsIndicator: () => null,
}));
vi.mock('@/features/files/components/IndexingStatus/IndexingStatusRail', () => ({ IndexingStatusRail: () => null }));
vi.mock('@/features/iris/components/Iris', () => ({ Iris: () => null }));
vi.mock('../RailSpacesSection', () => ({ RailSpacesSection: () => null }));

// The rail renders `null` under the mock above (and on a real idle vault), so
// this list is still the complete set of buttons Layout puts in the nav.
const NAV_LABELS = ['Home', 'Search', 'Library', 'Journal', 'Chat', 'References', 'Explorer', 'Studio', 'Review', 'Memory', 'Import', 'Keyboard shortcuts', 'Settings', 'Collapse sidebar'];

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

  it('opens Keyboard shortcuts from the rail button and from pressing ?', async () => {
    renderLayout('/home');

    await user.click(screen.getByRole('button', { name: 'Keyboard shortcuts' }));
    expect(await screen.findByRole('heading', { name: 'Keyboard shortcuts' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect(screen.queryByRole('heading', { name: 'Keyboard shortcuts' })).not.toBeInTheDocument();

    await user.keyboard('?');
    expect(await screen.findByRole('heading', { name: 'Keyboard shortcuts' })).toBeInTheDocument();
  });
});
