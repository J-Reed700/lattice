import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter, useNavigate } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { SearchInterface } from '../SearchInterface';

const h = vi.hoisted(() => ({
  searchHybrid: vi.fn(),
  searchDocuments: vi.fn(),
  getSettings: vi.fn(),
  openFileById: vi.fn(),
  openFile: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  VaultAPI: {
    searchHybrid: h.searchHybrid,
    searchDocuments: h.searchDocuments,
    getSettings: h.getSettings,
    openFileById: h.openFileById,
    openFile: h.openFile,
  },
  default: {
    searchHybrid: h.searchHybrid,
    searchDocuments: h.searchDocuments,
    getSettings: h.getSettings,
    openFileById: h.openFileById,
    openFile: h.openFile,
  },
}));

vi.mock('@/features/reading/components/FilePreviewModal', () => ({
  FilePreviewModal: () => null,
}));

function renderSearch(initialEntry = '/search', extraControls?: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[initialEntry]}>
        {extraControls}
        <SearchInterface />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe('SearchInterface ?q= sync', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.searchHybrid.mockResolvedValue({ ok: true, data: [] });
    h.searchDocuments.mockResolvedValue({ ok: true, data: [] });
    h.getSettings.mockResolvedValue({ ok: true, data: { search: { maxResults: 20 } } });
  });

  it('initializes from ?q= and runs the search immediately', async () => {
    renderSearch('/search?q=photosynthesis');

    expect(screen.getByRole('textbox', { name: 'Search your documents' })).toHaveValue('photosynthesis');
    await waitFor(() => {
      expect(h.searchHybrid).toHaveBeenCalled();
    });
    expect(JSON.stringify(h.searchHybrid.mock.calls[0])).toContain('photosynthesis');
    expect(await screen.findByText('No results for “photosynthesis”.')).toBeInTheDocument();
  });

  it('syncs when navigating to a new ?q= while already on /search', async () => {
    function NavControls() {
      const navigate = useNavigate();
      return (
        <button type="button" onClick={() => navigate('/search?q=mitosis')}>
          Run mitosis
        </button>
      );
    }

    renderSearch('/search?q=photosynthesis', <NavControls />);

    await waitFor(() => expect(h.searchHybrid).toHaveBeenCalled());
    expect(await screen.findByText('No results for “photosynthesis”.')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Run mitosis' }));
    expect(screen.getByRole('textbox', { name: 'Search your documents' })).toHaveValue('mitosis');
    await waitFor(() =>
      expect(JSON.stringify(h.searchHybrid.mock.calls.at(-1))).toContain('mitosis'),
    );
    expect(await screen.findByText('No results for “mitosis”.')).toBeInTheDocument();
  });

  it('honors searchSettings.maxResults and loads more results when the page limit is reached', async () => {
    h.getSettings.mockResolvedValue({ ok: true, data: { search: { maxResults: 5 } } });
    const makeHits = (count: number) =>
      Array.from({ length: count }, (_, i) => ({
        id: `chunk-${i + 1}`,
        documentId: `doc-${i + 1}`,
        title: `Paper ${i + 1}.pdf`,
        path: `/Archive/Paper ${i + 1}.pdf`,
        content: `Excerpt ${i + 1}`,
        score: 0.9 - i * 0.01,
        position: null,
        vectorScore: 0.8,
        bm25Score: 4.0,
        vectorRank: i,
        bm25Rank: i,
        metadata: {},
        highlights: [],
      }));

    h.searchHybrid.mockImplementation(async (_q: string, limit: number) => ({
      ok: true,
      data: makeHits(Math.min(limit, 8)),
    }));

    renderSearch('/search?q=enzymes');

    await waitFor(() => expect(h.searchHybrid).toHaveBeenCalledWith('enzymes', 5, 'hybrid'));
    const loadMore = await screen.findByRole('button', { name: 'Load more results' });
    fireEvent.click(loadMore);

    await waitFor(() => expect(h.searchHybrid).toHaveBeenCalledWith('enzymes', 10, 'hybrid'));
    expect(await screen.findByText('Paper 8.pdf')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Load more results' })).not.toBeInTheDocument();
  });
});
