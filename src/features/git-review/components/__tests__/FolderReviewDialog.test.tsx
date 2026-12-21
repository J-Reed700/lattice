import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { ok, reviewFixture } from '../../__tests__/fixtures';
import { FolderReviewDialog } from '../FolderReviewDialog';

function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

describe('FolderReviewDialog', () => {
  it('starts a Git-less folder baseline review', async () => {
    const user = userEvent.setup();
    const selectFolder = vi.fn().mockResolvedValue('/docs/Manuscript');
    const gitReviewCreate = vi.fn().mockResolvedValue(
      ok(reviewFixture({ id: 'r-folder', root: '/docs/Manuscript', comparison: { mode: 'folder_baseline', root: '/docs/Manuscript' } })),
    );
    const onClose = vi.fn();

    renderWithApi(
      <MemoryRouter initialEntries={['/review']}>
        <FolderReviewDialog onClose={onClose} />
        <Where />
      </MemoryRouter>,
      { selectFolder, gitReviewCreate, gitReviewLenses: vi.fn().mockResolvedValue(ok([])) },
    );

    await user.click(screen.getByRole('button', { name: /Choose folder/ }));
    expect(await screen.findByText('Manuscript')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Start review' }));

    await waitFor(() =>
      expect(gitReviewCreate).toHaveBeenCalledWith(
        '/docs/Manuscript',
        { mode: 'folder_baseline', root: '/docs/Manuscript' },
        null,
      ),
    );
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r-folder'));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('starts a two-folder comparison review', async () => {
    const user = userEvent.setup();
    const selectFolder = vi.fn().mockResolvedValueOnce('/docs/Proposal v1').mockResolvedValueOnce('/docs/Proposal v2');
    const gitReviewCreate = vi.fn().mockResolvedValue(
      ok(
        reviewFixture({
          id: 'r-folders',
          root: '/docs/Proposal v2',
          comparison: { mode: 'folder_comparison', baseRoot: '/docs/Proposal v1', headRoot: '/docs/Proposal v2' },
        }),
      ),
    );

    renderWithApi(
      <MemoryRouter initialEntries={['/review']}>
        <FolderReviewDialog onClose={vi.fn()} />
        <Where />
      </MemoryRouter>,
      { selectFolder, gitReviewCreate, gitReviewLenses: vi.fn().mockResolvedValue(ok([])) },
    );

    await user.click(screen.getByRole('tab', { name: 'Compare two folders' }));
    await user.click(screen.getByRole('button', { name: /Choose original folder/ }));
    await user.click(screen.getByRole('button', { name: /Choose revised folder/ }));
    await user.click(screen.getByRole('button', { name: 'Start review' }));

    await waitFor(() =>
      expect(gitReviewCreate).toHaveBeenCalledWith(
        '/docs/Proposal v2',
        { mode: 'folder_comparison', baseRoot: '/docs/Proposal v1', headRoot: '/docs/Proposal v2' },
        null,
      ),
    );
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r-folders'));
  });
});
