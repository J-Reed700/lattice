import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui';
import type { CompareTableDto } from '@/types/api/compare';

import { ComparePage } from '../ComparePage';

const compareDocuments = vi.fn();
const quickCapture = vi.fn();
const toastSuccess = vi.fn();
const toastError = vi.fn();

vi.mock('@/lib/api', () => {
  const api = {
    compareDocuments: (...args: unknown[]) => compareDocuments(...args),
    quickCapture: (...args: unknown[]) => quickCapture(...args),
  };
  return { VaultAPI: api, default: api };
});

vi.mock('@/stores/toastStore', () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccess(...args),
    error: (...args: unknown[]) => toastError(...args),
  },
}));

vi.mock('@/features/reading/components/FilePreviewModal', () => ({
  FilePreviewModal: (props: {
    isOpen?: boolean;
    source?: { documentId?: string; chunkId?: string; citationId?: number; anchoredBy?: Array<{ relation: string; anchors: Array<{ exact: string }> }> } | null;
    citations?: Array<{ citationId?: number }>;
    citationIndex?: number;
  }) =>
    props.isOpen ? (
      <div
        data-testid="compare-preview"
        data-doc={props.source?.documentId ?? ''}
        data-chunk={props.source?.chunkId ?? ''}
        data-citation-id={props.source?.citationId ?? ''}
        data-relation={props.source?.anchoredBy?.[0]?.relation ?? ''}
        data-anchor={props.source?.anchoredBy?.[0]?.anchors?.[0]?.exact ?? ''}
        data-total={props.citations?.length ?? 0}
        data-index={props.citationIndex ?? -1}
      />
    ) : null,
}));

const table: CompareTableDto = {
  columns: ['method'],
  rows: [
    {
      documentId: 'doc_1',
      title: 'trial.pdf',
      filePath: '/vault/trial.pdf',
      cells: [{ value: 'randomised controlled trial', citation: null }],
      error: null,
      degraded: null,
    },
    {
      documentId: 'doc_2',
      title: 'review.pdf',
      filePath: '/vault/review.pdf',
      cells: [{ value: null, citation: null }],
      error: null,
      degraded: null,
    },
  ],
  modelName: 'llama-3',
  generatedAt: '2026-09-06T12:00:00.000Z',
};

function renderPage(entry: string) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: 0 } },
  });
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter initialEntries={[entry]}>
          <ComparePage />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('ComparePage', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    compareDocuments.mockResolvedValue({ ok: true, data: table });
    quickCapture.mockResolvedValue({
      ok: true,
      data: { noteId: 'note_1', noteTitle: 'Daily Notes · Sep 6', created: false },
    });
  });

  it('asks for two documents before offering the editor', () => {
    renderPage('/compare?ids=doc_1');
    expect(
      screen.getByText('Select two or more documents in the Library to compare them.'),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText('Columns')).not.toBeInTheDocument();
    expect(compareDocuments).not.toHaveBeenCalled();
  });

  it('runs the columns from the URL and renders the table', async () => {
    renderPage('/compare?ids=doc_1,doc_2&columns=method');

    await waitFor(() => expect(screen.getByText('trial.pdf')).toBeInTheDocument());
    expect(compareDocuments).toHaveBeenCalledWith({
      documentIds: ['doc_1', 'doc_2'],
      columns: ['method'],
    });
    expect(screen.getByText('randomised controlled trial')).toBeInTheDocument();
    expect(screen.getByText('not stated')).toBeInTheDocument();
    expect(screen.getByText('2 documents')).toBeInTheDocument();
    expect(screen.getByText('1 column')).toBeInTheDocument();
  });

  it('re-running with the same columns asks again instead of doing nothing', async () => {
    const user = userEvent.setup();
    renderPage('/compare?ids=doc_1,doc_2&columns=method');

    await waitFor(() => expect(compareDocuments).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole('button', { name: 'Compare' }));
    await waitFor(() => expect(compareDocuments).toHaveBeenCalledTimes(2));
  });

  it('saves to the journal and names the page it landed on', async () => {
    const user = userEvent.setup();
    renderPage('/compare?ids=doc_1,doc_2&columns=method');

    await waitFor(() => expect(screen.getByText('trial.pdf')).toBeInTheDocument());
    await user.click(screen.getByRole('button', { name: 'Save to journal' }));

    await waitFor(() => expect(quickCapture).toHaveBeenCalledTimes(1));
    expect(quickCapture.mock.calls[0][0]).toContain('| Document | method |');
    expect(toastSuccess).toHaveBeenCalledWith(
      'Comparison saved to "Daily Notes · Sep 6".',
      expect.objectContaining({ action: expect.objectContaining({ label: 'Open' }) }),
    );
  });

  it('reports a failed run and offers to try again', async () => {
    compareDocuments.mockResolvedValue({ ok: false, error: 'No model is loaded.' });
    renderPage('/compare?ids=doc_1,doc_2&columns=method');

    await waitFor(() =>
      expect(screen.getByText(/No model is loaded\./)).toBeInTheDocument(),
    );
    expect(screen.getByRole('button', { name: 'Try again' })).toBeInTheDocument();
  });

  it('opens FilePreviewModal with backend citationId, cites support, and full citations list', async () => {
    const user = userEvent.setup();
    compareDocuments.mockResolvedValue({
      ok: true,
      data: {
        ...table,
        rows: [
          {
            ...table.rows[0]!,
            cells: [{
              value: 'randomised controlled trial',
              citation: {
                number: 6,
                chunkId: 'chunk_1',
                excerpt: 'Participants were randomly assigned.',
                support: { relation: 'cites', anchors: [{ exact: 'Participants were randomly assigned.', span: null }] },
              },
            }],
          },
          {
            ...table.rows[1]!,
            cells: [{
              value: 'meta-analysis',
              citation: {
                number: 7,
                chunkId: 'chunk_2',
                excerpt: 'We pooled twelve prior cohorts.',
                support: { relation: 'cites', anchors: [{ exact: 'We pooled twelve prior cohorts.', span: null }] },
              },
            }],
          },
        ],
      },
    });
    renderPage('/compare?ids=doc_1,doc_2&columns=method');

    await user.click(await screen.findByRole('button', { name: /\[7\] We pooled twelve prior cohorts\./ }));
    const preview = screen.getByTestId('compare-preview');
    expect(preview).toHaveAttribute('data-doc', 'doc_2');
    expect(preview).toHaveAttribute('data-chunk', 'chunk_2');
    expect(preview).toHaveAttribute('data-citation-id', '7');
    expect(preview).toHaveAttribute('data-relation', 'cites');
    expect(preview).toHaveAttribute('data-anchor', 'We pooled twelve prior cohorts.');
    expect(preview).toHaveAttribute('data-total', '2');
    expect(preview).toHaveAttribute('data-index', '1');
  });
});
