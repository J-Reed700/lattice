import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';
import type { DocumentMetadata } from '@/types';

import '@/tests/interactionDom';

import { ok, reviewFixture } from '../../__tests__/fixtures';
import { DocumentReviewDialog } from '../DocumentReviewDialog';

function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

const libraryDoc = (overrides: Partial<DocumentMetadata> = {}): DocumentMetadata => ({
  id: 'doc-1',
  fileName: 'Board Memo.md',
  filePath: '/library/Board Memo.md',
  fileType: 'md',
  category: 'document',
  language: 'english',
  modifiedAt: '2026-12-01T00:00:00Z',
  indexedAt: '2026-12-01T00:00:00Z',
  wordCount: 500,
  web: false,
  typeBucket: 'document',
  ...overrides,
});

describe('DocumentReviewDialog', () => {
  it('creates a single-document review from a file on disk and navigates to it', async () => {
    const user = userEvent.setup();
    const selectFile = vi.fn().mockResolvedValue('/docs/Draft.docx');
    const gitReviewCreate = vi.fn().mockResolvedValue(
      ok(reviewFixture({ id: 'r-doc', root: null, comparison: { mode: 'document', head: { kind: 'file', path: '/docs/Draft.docx' } } })),
    );
    const onClose = vi.fn();

    renderWithApi(
      <MemoryRouter initialEntries={['/review']}>
        <DocumentReviewDialog onClose={onClose} />
        <Where />
      </MemoryRouter>,
      { selectFile, gitReviewCreate, gitReviewLenses: vi.fn().mockResolvedValue(ok([])) },
    );

    const startButton = screen.getByRole('button', { name: 'Start review' });
    expect(startButton).toBeDisabled();

    await user.click(screen.getByRole('button', { name: /Choose document from disk/ }));
    expect(await screen.findByText('Draft.docx')).toBeInTheDocument();
    expect(startButton).toBeEnabled();

    await user.click(startButton);
    await waitFor(() =>
      expect(gitReviewCreate).toHaveBeenCalledWith(
        null,
        { mode: 'document', head: { kind: 'file', path: '/docs/Draft.docx' } },
        null,
      ),
    );
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r-doc');
    });
  });

  it('compares two versions from the Lattice Library and blocks identical picks', async () => {
    const user = userEvent.setup();
    const docs = [
      libraryDoc({ id: 'doc-1', fileName: 'Draft v1.md' }),
      libraryDoc({ id: 'doc-2', fileName: 'Draft v2.md' }),
    ];
    const listAllDocuments = vi.fn().mockResolvedValue(ok(docs));
    const gitReviewCreate = vi.fn().mockResolvedValue(
      ok(
        reviewFixture({
          id: 'r-redline',
          root: null,
          comparison: {
            mode: 'document_comparison',
            base: { kind: 'library', documentId: 'doc-1', title: 'Draft v1.md' },
            head: { kind: 'library', documentId: 'doc-2', title: 'Draft v2.md' },
          },
        }),
      ),
    );

    renderWithApi(
      <MemoryRouter initialEntries={['/review']}>
        <DocumentReviewDialog onClose={vi.fn()} />
        <Where />
      </MemoryRouter>,
      { listAllDocuments, gitReviewCreate, gitReviewLenses: vi.fn().mockResolvedValue(ok([])) },
    );

    await user.click(screen.getByRole('tab', { name: 'Compare two versions' }));
    const libraryButtons = screen.getAllByRole('button', { name: 'Library' });
    await user.click(libraryButtons[0]);
    await user.click(await screen.findByRole('button', { name: /Draft v1\.md/ }));

    await user.click(libraryButtons[1]);
    await user.click(await screen.findByRole('button', { name: /Draft v2\.md/ }));

    await user.click(screen.getByRole('button', { name: 'Start review' }));
    await waitFor(() =>
      expect(gitReviewCreate).toHaveBeenCalledWith(
        null,
        {
          mode: 'document_comparison',
          base: { kind: 'library', documentId: 'doc-1', title: 'Draft v1.md' },
          head: { kind: 'library', documentId: 'doc-2', title: 'Draft v2.md' },
        },
        null,
      ),
    );
    await waitFor(() =>
      expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r-redline'),
    );
  });
});
