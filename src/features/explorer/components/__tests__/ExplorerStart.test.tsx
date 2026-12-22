import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type { CorpusSourceDto } from '@/features/corpus';
import type { ExplorerFolder } from '@/features/explorer/hooks/useExplorerFolders';

import { ExplorerStart } from '../ExplorerStart';

const mocks = vi.hoisted(() => ({
  explorerFoldersList: vi.fn(),
  corpusListSources: vi.fn(),
  apiCall: vi.fn(),
}));

vi.mock('@/shared/ipc/transport', () => ({ apiCall: mocks.apiCall }));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => undefined),
}));

const HOME = '/Users/ada';

function makeExplorerFolder(root: string, name: string): ExplorerFolder {
  return {
    root,
    name,
    pinned: false,
    addedAt: '2026-12-01T00:00:00.000Z',
    lastOpenedAt: '2026-12-10T00:00:00.000Z',
    exists: true,
    threadCount: 0,
    index: {
      state: 'indexed',
      filesTotal: 100,
      filesIndexed: 100,
      passagesTotal: 500,
      passagesEmbedded: 500,
      bytes: 1024 * 1024,
      indexRoot: null,
      etaSeconds: null,
      message: null,
    },
    instructions: null,
    spaceId: 'space_general',
    lastThreadId: null,
  };
}

function makeCorpusSource(overrides: Partial<CorpusSourceDto> = {}): CorpusSourceDto {
  return {
    id: 'library:notes',
    provider: 'library',
    name: 'Research Notes',
    displayPath: '~/Documents/Research Notes',
    rootPath: `${HOME}/Documents/Research Notes`,
    exists: true,
    pinned: false,
    entryCount: 48,
    lastActivityAt: '2026-12-10T00:00:00.000Z',
    indexStatus: {
      state: 'indexed',
      filesTotal: 48,
      filesIndexed: 48,
      passagesTotal: 200,
      passagesEmbedded: 200,
      etaSeconds: null,
      message: null,
    },
    capabilities: {
      browseable: true,
      readable: true,
      searchable: true,
      inVaultSearch: true,
      openInExplorer: true,
      revealInFileManager: true,
      supportsCollections: true,
      supportsSpaces: true,
      supportsNeighborhood: true,
      hasWebItems: false,
      renamable: true,
      deletable: true,
    },
    ...overrides,
  };
}

function renderStart(onOpen = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const api = {
    explorerFoldersList: mocks.explorerFoldersList,
    corpusListSources: mocks.corpusListSources,
  } as unknown as ApiClient;

  render(
    <ApiProvider client={api}>
      <QueryClientProvider client={client}>
        <ExplorerStart opening={null} onChoose={vi.fn()} onOpen={onOpen} />
      </QueryClientProvider>
    </ApiProvider>,
  );
  return { onOpen };
}

describe('ExplorerStart "From your Library" section', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.apiCall.mockResolvedValue({ ok: true, data: [] });
  });

  it('shows eligible Library folders deduplicated against Your folders and opens them on click', async () => {
    const existingRoot = `${HOME}/Code/already-open`;
    const libraryOnlyRoot = `${HOME}/Documents/Research Notes`;

    mocks.explorerFoldersList.mockResolvedValue({
      ok: true,
      data: {
        home: HOME,
        folders: [makeExplorerFolder(existingRoot, 'already-open')],
      },
    });

    mocks.corpusListSources.mockResolvedValue({
      ok: true,
      data: {
        sources: [
          // Eligible Library folder not yet in Explorer -> shown
          makeCorpusSource({
            id: 'library:research',
            name: 'Research Notes',
            rootPath: libraryOnlyRoot,
            entryCount: 48,
          }),
          // Duplicate of an Explorer folder -> deduplicated out
          makeCorpusSource({
            id: 'library:dup',
            name: 'already-open',
            rootPath: existingRoot,
          }),
          // Non-vault Explorer source (`inVaultSearch: false`) -> excluded
          makeCorpusSource({
            id: 'explorer:other',
            provider: 'explorer',
            name: 'Other Repo',
            rootPath: `${HOME}/Code/other`,
            capabilities: { ...makeCorpusSource().capabilities, inVaultSearch: false },
          }),
          // Internal/virtual Library source (`openInExplorer: false`) -> excluded
          makeCorpusSource({
            id: 'library:web',
            name: 'Web Archives',
            rootPath: null,
            capabilities: { ...makeCorpusSource().capabilities, openInExplorer: false },
          }),
          // Missing on disk -> excluded
          makeCorpusSource({
            id: 'library:missing',
            name: 'Unmounted Drive',
            rootPath: '/Volumes/Gone',
            exists: false,
          }),
        ],
        providerErrors: [],
      },
    });

    const { onOpen } = renderStart();

    expect(await screen.findByRole('heading', { name: 'From your Library' })).toBeInTheDocument();
    expect(screen.getByText('Research Notes')).toBeInTheDocument();
    expect(screen.getByText('~/Documents/Research Notes')).toBeInTheDocument();
    expect(screen.getByText('Library · 48 files')).toBeInTheDocument();
    expect(screen.queryByText('Other Repo')).not.toBeInTheDocument();
    expect(screen.queryByText('Web Archives')).not.toBeInTheDocument();
    expect(screen.queryByText('Unmounted Drive')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Research Notes/ }));
    expect(onOpen).toHaveBeenCalledWith({ root: libraryOnlyRoot, name: 'Research Notes' });
  });

  it('omits the section when no eligible Library folders exist', async () => {
    mocks.explorerFoldersList.mockResolvedValue({
      ok: true,
      data: { home: HOME, folders: [] },
    });
    mocks.corpusListSources.mockResolvedValue({
      ok: true,
      data: { sources: [], providerErrors: [] },
    });

    renderStart();

    await waitFor(() => {
      expect(screen.getByRole('heading', { name: 'Folder Explorer' })).toBeInTheDocument();
    });
    expect(screen.queryByRole('heading', { name: 'From your Library' })).not.toBeInTheDocument();
  });

  it('shows a degraded-provider warning with Retry instead of silently vanishing and omits provider prefixes', async () => {
    mocks.explorerFoldersList.mockResolvedValue({
      ok: true,
      data: { home: HOME, folders: [] },
    });
    mocks.corpusListSources.mockResolvedValueOnce({
      ok: true,
      data: {
        sources: [],
        providerErrors: [{ provider: 'library', message: 'Database error' }],
      },
    });
    mocks.corpusListSources.mockResolvedValueOnce({
      ok: true,
      data: {
        sources: [makeCorpusSource({ id: 'library:recovered', name: 'Recovered Notes' })],
        providerErrors: [],
      },
    });

    renderStart();

    expect(await screen.findByRole('heading', { name: 'From your Library' })).toBeInTheDocument();
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent('Couldn\u2019t load all Library folders.');
    expect(status).toHaveAttribute('title', 'Database error');
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Recovered Notes')).toBeInTheDocument();
  });

  it('ignores explorer-only provider errors in the From your Library section', async () => {
    mocks.explorerFoldersList.mockResolvedValue({
      ok: true,
      data: { home: HOME, folders: [] },
    });
    mocks.corpusListSources.mockResolvedValue({
      ok: true,
      data: {
        sources: [],
        providerErrors: [{ provider: 'explorer', message: 'Database error' }],
      },
    });

    renderStart();

    // Shown once the folder list has answered; until then the page's own loading outline is a status.
    expect(await screen.findByRole('heading', { name: 'Open a local folder workspace' })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Folder Explorer' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: 'From your Library' })).not.toBeInTheDocument();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('retains the Library warning with disabled Retrying… while initial-load Retry is pending', async () => {
    let resolveRetry!: (value: unknown) => void;
    const retryPromise = new Promise((resolve) => {
      resolveRetry = resolve;
    });

    mocks.explorerFoldersList.mockResolvedValue({
      ok: true,
      data: { home: HOME, folders: [] },
    });
    mocks.corpusListSources
      .mockResolvedValueOnce({ ok: false, error: 'Database error' })
      .mockImplementationOnce(() => retryPromise);

    renderStart();

    expect(await screen.findByRole('heading', { name: 'From your Library' })).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('Library folders couldn\u2019t be loaded.');

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByRole('button', { name: 'Retrying…' })).toBeDisabled();
    expect(screen.getByRole('heading', { name: 'From your Library' })).toBeInTheDocument();

    await act(async () => {
      resolveRetry({
        ok: true,
        data: {
          sources: [makeCorpusSource({ id: 'library:restored', name: 'Restored Notes' })],
          providerErrors: [],
        },
      });
    });

    expect(await screen.findByText('Restored Notes')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});
