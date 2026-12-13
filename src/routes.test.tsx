import { render, screen } from '@testing-library/react';
import { Outlet, RouterProvider } from 'react-router';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { preloadAppShell, router } from './routes';

const mocks = vi.hoisted(() => ({
  shouldThrowHome: false,
}));

vi.mock('./components/RootLayout', () => ({
  RootLayout: () => <Outlet />,
}));

vi.mock('./components/Layout/Layout', () => ({
  Layout: () => (
    <div data-testid="mock-layout">
      <Outlet />
    </div>
  ),
}));

vi.mock('./features/dashboard/components/Dashboard', () => ({
  Dashboard: () => {
    if (mocks.shouldThrowHome) throw new Error('Dashboard exploded');
    return <div>Mock Dashboard</div>;
  },
}));

vi.mock('./features/dashboard', () => ({
  Dashboard: () => {
    if (mocks.shouldThrowHome) throw new Error('Dashboard exploded');
    return <div>Mock Dashboard</div>;
  },
}));

vi.mock('@/features/journal', () => ({
  JournalWorkspace: () => <div>Mock Journal</div>,
}));

describe('routes code-splitting', () => {
  afterEach(() => {
    mocks.shouldThrowHome = false;
  });

  it('preloads the lazy Layout shell and renders the default /journals route', async () => {
    preloadAppShell();
    await router.navigate('/');
    render(<RouterProvider router={router} />);

    expect(await screen.findByTestId('mock-layout')).toBeInTheDocument();
    expect(await screen.findByText('Mock Journal')).toBeInTheDocument();
  });

  it('isolates errors inside a lazy route via SectionErrorBoundary without crashing the shell', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    mocks.shouldThrowHome = true;

    await router.navigate('/home');
    render(<RouterProvider router={router} />);

    expect(await screen.findByTestId('mock-layout')).toBeInTheDocument();
    expect(await screen.findByText(/Couldn't load Home/i)).toBeInTheDocument();
    expect(screen.getByText(/Dashboard exploded/i)).toBeInTheDocument();
    consoleError.mockRestore();
  });
});
