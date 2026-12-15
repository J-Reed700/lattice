import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type { CorpusProviderErrorDto, CorpusSourceDto } from '@/features/corpus';

import { LibraryRail } from './LibraryRail';

const mocks = vi.hoisted(() => ({
  data: { sources: [] as CorpusSourceDto[], providerErrors: [] as CorpusProviderErrorDto[] } as
    | { sources: CorpusSourceDto[]; providerErrors: CorpusProviderErrorDto[] }
    | undefined,
  isError: false,
  error: null as Error | null,
  isFetching: false,
  isRefetching: false,
  refetch: vi.fn(),
}));

vi.mock('@/features/files/hooks/useIndexedFoldersQuery', () => ({
  useIndexedFoldersQuery: () => ({ data: [] }),
}));
vi.mock('@/features/corpus', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/features/corpus')>()),
  useCorpusSourcesQuery: () => ({
    data: mocks.data,
    isError: mocks.isError,
    error: mocks.error,
    isFetching: mocks.isFetching,
    isRefetching: mocks.isRefetching,
    refetch: mocks.refetch,
  }),
}));

const makeSource = (overrides: Partial<CorpusSourceDto> = {}): CorpusSourceDto => ({
  id: 'explorer:1234',
  provider: 'explorer',
  name: 'lattice',
  displayPath: '~/Projects/lattice',
  rootPath: '/Users/ada/Projects/lattice',
  exists: true,
  pinned: false,
  entryCount: 1520,
  lastActivityAt: '2026-12-10T00:00:00.000Z',
  indexStatus: {
    state: 'indexed',
    filesTotal: 1520,
    filesIndexed: 1520,
    passagesTotal: 9000,
    passagesEmbedded: 9000,
    etaSeconds: null,
    message: null,
  },
  capabilities: {
    browseable: true,
    readable: true,
    searchable: true,
    inVaultSearch: false,
    openInExplorer: true,
    revealInFileManager: true,
    supportsCollections: false,
    supportsSpaces: false,
    supportsNeighborhood: false,
    hasWebItems: false,
    renamable: false,
    deletable: false,
  },
  ...overrides,
});

const renderRail = (props: Partial<React.ComponentProps<typeof LibraryRail>> = {}) => {
  const onScopeChange = vi.fn();
  const onOpenInExplorer = vi.fn();
  const utils = render(
    <TooltipProvider>
      <LibraryRail
        scope={{ kind: 'all' }}
        onScopeChange={onScopeChange}
        onOpenInExplorer={onOpenInExplorer}
        collections={[]}
        onCreateCollection={vi.fn()}
        savedSearches={[]}
        activeSavedSearchId={null}
        onApplySavedSearch={vi.fn()}
        onRenameSavedSearch={vi.fn()}
        onCreateSavedSearch={vi.fn()}
        themes={[]}
        themesEnabled={false}
        hasRunThemes={false}
        isFindingThemes={false}
        themeProgress={null}
        onFindThemes={vi.fn()}
        {...props}
      />
    </TooltipProvider>,
  );
  return { ...utils, onScopeChange, onOpenInExplorer };
};

describe('LibraryRail Workspaces section', () => {
  beforeEach(() => {
    mocks.data = { sources: [], providerErrors: [] };
    mocks.isError = false;
    mocks.error = null;
    mocks.isFetching = false;
    mocks.isRefetching = false;
    mocks.refetch.mockReset().mockResolvedValue(undefined);
  });

  it('hides Workspaces when only vault-indexed or non-browseable sources exist', () => {
    mocks.data = {
      sources: [
        makeSource({
          id: 'library:1',
          provider: 'library',
          name: 'Vault Notes',
          capabilities: { ...makeSource().capabilities, inVaultSearch: true },
        }),
        makeSource({
          id: 'custom:2',
          provider: 'custom',
          name: 'Hidden',
          capabilities: { ...makeSource().capabilities, browseable: false },
        }),
      ],
      providerErrors: [],
    };
    renderRail();
    expect(screen.queryByRole('heading', { name: 'Workspaces' })).not.toBeInTheDocument();
  });

  it('renders browseable external corpus sources, selects corpus scope, and opens in Explorer when capable', () => {
    const repo = makeSource({ id: 'explorer:repo', name: 'lattice', entryCount: 1520 });
    const readonlySource = makeSource({
      id: 'course:1',
      provider: 'course',
      name: 'Algorithms Pack',
      rootPath: null,
      entryCount: 42,
      capabilities: {
        ...makeSource().capabilities,
        openInExplorer: false,
      },
    });
    mocks.data = { sources: [repo, readonlySource], providerErrors: [] };

    const { onScopeChange, onOpenInExplorer } = renderRail({
      scope: { kind: 'corpus', sourceId: 'explorer:repo' },
    });

    expect(screen.getByRole('heading', { name: 'Workspaces' })).toBeInTheDocument();
    const repoButton = screen.getByRole('button', { name: /^lattice/ });
    expect(repoButton).toHaveAttribute('aria-current', 'page');
    expect(repoButton).toHaveTextContent(`lattice${(1520).toLocaleString()}`);

    fireEvent.click(screen.getByRole('button', { name: /^Algorithms Pack/ }));
    expect(onScopeChange).toHaveBeenCalledWith({ kind: 'corpus', sourceId: 'course:1' });

    fireEvent.click(screen.getByRole('button', { name: 'Open lattice in Explorer' }));
    expect(onOpenInExplorer).toHaveBeenCalledWith('/Users/ada/Projects/lattice');
    expect(screen.queryByRole('button', { name: 'Open Algorithms Pack in Explorer' })).not.toBeInTheDocument();
  });

  it('shows indexing and missing trailing statuses honestly', () => {
    mocks.data = {
      sources: [
        makeSource({
          id: 'explorer:indexing',
          name: 'compiler',
          entryCount: 10,
          indexStatus: { ...makeSource().indexStatus, state: 'indexing' },
        }),
        makeSource({
          id: 'explorer:gone',
          name: 'old-drive',
          exists: false,
        }),
      ],
      providerErrors: [],
    };
    renderRail();
    expect(screen.getByRole('button', { name: /^compiler/ })).toHaveTextContent('compilerindexing');
    expect(screen.getByRole('button', { name: /^old-drive/ })).toHaveTextContent('old-drivemissing');
  });

  it('surfaces degraded workspace provider warnings without provider prefix even when sources is empty', () => {
    mocks.data = {
      sources: [],
      providerErrors: [
        { provider: 'explorer', message: 'Database error' },
        { provider: 'course', message: 'Database error' },
      ],
    };
    renderRail();

    expect(screen.getByRole('heading', { name: 'Workspaces' })).toBeInTheDocument();
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent('Couldn\u2019t load all workspaces.');
    expect(status).toHaveAttribute('title', 'Database error');

    const retry = screen.getByRole('button', { name: 'Retry' });
    expect(retry).not.toBeDisabled();
    fireEvent.click(retry);
    expect(mocks.refetch).toHaveBeenCalledTimes(1);
  });

  it('ignores library-only provider errors in the Workspaces section', () => {
    mocks.data = {
      sources: [],
      providerErrors: [{ provider: 'library', message: 'Database error' }],
    };
    renderRail();
    expect(screen.queryByRole('heading', { name: 'Workspaces' })).not.toBeInTheDocument();
  });

  it('keeps the workspace warning visible with disabled Retrying… while initial-load retry is pending', async () => {
    let resolveRetry!: () => void;
    mocks.data = undefined;
    mocks.isError = true;
    mocks.error = new Error('Database error');
    mocks.refetch.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          resolveRetry = resolve;
        }),
    );

    const { rerender } = renderRail();
    expect(screen.getByRole('alert')).toHaveTextContent('Workspaces couldn\u2019t be loaded.');

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));

    // Simulate TanStack Query returning to pending/fetching with data still undefined.
    mocks.isError = false;
    mocks.isFetching = true;
    rerender(
      <TooltipProvider>
        <LibraryRail
          scope={{ kind: 'all' }}
          onScopeChange={vi.fn()}
          onOpenInExplorer={vi.fn()}
          collections={[]}
          onCreateCollection={vi.fn()}
          savedSearches={[]}
          activeSavedSearchId={null}
          onApplySavedSearch={vi.fn()}
          onRenameSavedSearch={vi.fn()}
          onCreateSavedSearch={vi.fn()}
          themes={[]}
          themesEnabled={false}
          hasRunThemes={false}
          isFindingThemes={false}
          themeProgress={null}
          onFindThemes={vi.fn()}
        />
      </TooltipProvider>,
    );

    expect(screen.getByRole('heading', { name: 'Workspaces' })).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('Workspaces couldn\u2019t be loaded.');
    expect(screen.getByRole('button', { name: 'Retrying…' })).toBeDisabled();

    await act(async () => {
      mocks.isFetching = false;
      mocks.data = { sources: [], providerErrors: [] };
      resolveRetry();
    });

    await waitFor(() => {
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    });
  });

  it('disables the workspace warning Retry button while refetching', () => {
    mocks.isError = true;
    mocks.error = new Error('all providers offline');
    mocks.isRefetching = true;
    renderRail();

    expect(screen.getByRole('alert')).toHaveTextContent('Workspaces couldn\u2019t be loaded.');
    expect(screen.getByRole('button', { name: 'Retrying…' })).toBeDisabled();
  });
});
