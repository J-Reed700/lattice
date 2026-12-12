import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { createMemoryRouter, Link, MemoryRouter, RouterProvider } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { ROOT } from '../../__tests__/fixtures';
import { registerColumnFlush } from '../../stores/editViewStore';
import { ReviewLeaveGuard } from '../ReviewLeaveGuard';

// The shared file editor decides what is unsaved and asks the person; the guard only asks it, through its public surface.
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

function renderReview() {
  const router = createMemoryRouter(
    [
      {
        path: '/review',
        element: (
          <>
            <ReviewLeaveGuard reviewId="r1" root={ROOT} />
            <p>Review page</p>
            <Link to="/explorer">Go to Explorer</Link>
            <Link to="/review?review=r2">Open another review</Link>
            <Link to="/review">Go to the start screen</Link>
            <Link to="/review?review=r1&path=src%2Fb.rs&line=4">Open a file by link</Link>
          </>
        ),
      },
      { path: '/explorer', element: <p>Explorer page</p> },
    ],
    { initialEntries: ['/review?review=r1'] },
  );
  render(<RouterProvider router={router} />);
  return router;
}

/** A file of the review with text typed in and not saved. */
const typeInto = (path: string) => {
  fileOnDisk(ROOT, path, 'one\n');
  typedInto(ROOT, path, 'two\n');
};

beforeEach(() => resetFileEdit());

describe('ReviewLeaveGuard', () => {
  it('lets the person go to another page when nothing is unsaved', async () => {
    const user = userEvent.setup();
    const router = renderReview();

    await user.click(screen.getByRole('link', { name: 'Go to Explorer' }));

    await waitFor(() => expect(router.state.location.pathname).toBe('/explorer'));
    expect(fileEdit.guards).toEqual([]);
  });

  it('asks about the unsaved files first, and goes on once the person says to', async () => {
    const user = userEvent.setup();
    typeInto('src/a.rs');
    typeInto('src/c.rs');
    const router = renderReview();

    await user.click(screen.getByRole('link', { name: 'Go to Explorer' }));

    await waitFor(() => expect(router.state.location.pathname).toBe('/explorer'));
    expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs', 'src/c.rs'] }]);
  });

  it('stays in the review when the person does, and asks again the next time', async () => {
    const user = userEvent.setup();
    typeInto('src/a.rs');
    fileEdit.guardAnswer = false;
    const router = renderReview();

    await user.click(screen.getByRole('link', { name: 'Go to Explorer' }));
    await waitFor(() => expect(fileEdit.guards).toHaveLength(1));
    expect(router.state.location.pathname).toBe('/review');
    expect(screen.getByText('Review page')).toBeInTheDocument();

    await user.click(screen.getByRole('link', { name: 'Go to Explorer' }));
    await waitFor(() => expect(fileEdit.guards).toHaveLength(2));
    expect(router.state.location.pathname).toBe('/review');
  });

  it.each(['Open another review', 'Go to the start screen'])('asks before %s, which ends this review as a page does', async (link) => {
    const user = userEvent.setup();
    typeInto('src/a.rs');
    const router = renderReview();

    await user.click(screen.getByRole('link', { name: link }));

    await waitFor(() => expect(router.state.location.search).not.toBe('?review=r1'));
    expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]);
  });

  it('does not ask for a link that stays in this review', async () => {
    const user = userEvent.setup();
    typeInto('src/a.rs');
    const router = renderReview();

    await user.click(screen.getByRole('link', { name: 'Open a file by link' }));

    await waitFor(() => expect(router.state.location.search).toBe('?review=r1&path=src%2Fb.rs&line=4'));
    expect(fileEdit.guards).toEqual([]);
  });

  it('takes what the columns have typed and not handed over before it looks', async () => {
    const user = userEvent.setup();
    fileOnDisk(ROOT, 'src/a.rs', 'one\n');
    const unregister = registerColumnFlush(() => typedInto(ROOT, 'src/a.rs', 'two\n'));
    try {
      renderReview();

      await user.click(screen.getByRole('link', { name: 'Go to Explorer' }));

      await waitFor(() => expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]));
    } finally {
      unregister();
    }
  });

  it('has nothing to guard where there is no data router to leave through', () => {
    render(
      <MemoryRouter>
        <ReviewLeaveGuard reviewId="r1" root={ROOT} />
        <p>No router to block</p>
      </MemoryRouter>,
    );

    expect(screen.getByText('No router to block')).toBeInTheDocument();
  });
});
