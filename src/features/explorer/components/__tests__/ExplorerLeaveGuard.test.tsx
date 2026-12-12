import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { createMemoryRouter, Link, MemoryRouter, RouterProvider } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ExplorerLeaveGuard } from '../ExplorerLeaveGuard';

const ROOT = '/work/app';

// The file editor decides what is unsaved and asks the person; the guard only asks it, through its public surface.
const h = vi.hoisted(() => ({ dirty: [] as string[], confirm: vi.fn() }));
vi.mock('@/features/file-edit', () => ({
  dirtyPaths: () => h.dirty,
  confirmLeaving: h.confirm,
  useUnsavedGuard: () => h.confirm,
}));

function renderExplorer() {
  const router = createMemoryRouter(
    [
      {
        path: '/explorer',
        element: (
          <>
            <ExplorerLeaveGuard root={ROOT} />
            <p>Explorer page</p>
            <Link to="/review">Go to Review</Link>
            <Link to="/explorer?path=src%2Fb.rs">Open a file by link</Link>
          </>
        ),
      },
      { path: '/review', element: <p>Review page</p> },
    ],
    { initialEntries: ['/explorer'] },
  );
  render(<RouterProvider router={router} />);
  return router;
}

beforeEach(() => {
  h.dirty = [];
  h.confirm.mockReset();
  h.confirm.mockResolvedValue(true);
});

describe('ExplorerLeaveGuard', () => {
  it('lets the person go to another page when nothing is unsaved', async () => {
    const user = userEvent.setup();
    const router = renderExplorer();

    await user.click(screen.getByRole('link', { name: 'Go to Review' }));

    await waitFor(() => expect(router.state.location.pathname).toBe('/review'));
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('asks about the unsaved files first, and goes on once the person says to', async () => {
    const user = userEvent.setup();
    h.dirty = ['src/a.rs', 'src/c.rs'];
    const router = renderExplorer();

    await user.click(screen.getByRole('link', { name: 'Go to Review' }));

    await waitFor(() => expect(router.state.location.pathname).toBe('/review'));
    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/a.rs', 'src/c.rs']);
  });

  it('stays in Explorer when the person does, and asks again the next time', async () => {
    const user = userEvent.setup();
    h.dirty = ['src/a.rs'];
    h.confirm.mockResolvedValue(false);
    const router = renderExplorer();

    await user.click(screen.getByRole('link', { name: 'Go to Review' }));
    await waitFor(() => expect(h.confirm).toHaveBeenCalledTimes(1));
    expect(router.state.location.pathname).toBe('/explorer');
    expect(screen.getByText('Explorer page')).toBeInTheDocument();

    await user.click(screen.getByRole('link', { name: 'Go to Review' }));
    await waitFor(() => expect(h.confirm).toHaveBeenCalledTimes(2));
    expect(router.state.location.pathname).toBe('/explorer');
  });

  it('does not ask for a link that stays in Explorer', async () => {
    const user = userEvent.setup();
    h.dirty = ['src/a.rs'];
    const router = renderExplorer();

    await user.click(screen.getByRole('link', { name: 'Open a file by link' }));

    await waitFor(() => expect(router.state.location.search).toBe('?path=src%2Fb.rs'));
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('has nothing to guard where there is no data router to leave through', () => {
    render(
      <MemoryRouter>
        <ExplorerLeaveGuard root={ROOT} />
        <p>No router to block</p>
      </MemoryRouter>,
    );

    expect(screen.getByText('No router to block')).toBeInTheDocument();
  });
});
