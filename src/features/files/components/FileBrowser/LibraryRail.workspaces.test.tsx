import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type { CorpusSourceDto } from '@/features/corpus';

import { LibraryRail } from './LibraryRail';

const mocks = vi.hoisted(() => ({
  sources: [] as CorpusSourceDto[],
}));

vi.mock('@/features/files/hooks/useIndexedFoldersQuery', () => ({
  useIndexedFoldersQuery: () => ({ data: [] }),
}));
vi.mock('@/features/corpus', () => ({
  useCorpusSourcesQuery: () => ({ data: mocks.sources }),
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
  render(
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
  return { onScopeChange, onOpenInExplorer };
};

describe('LibraryRail Workspaces section', () => {
  beforeEach(() => {
    mocks.sources = [];
  });

  it('hides Workspaces when only vault-indexed or non-browseable sources exist', () => {
    mocks.sources = [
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
    ];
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
    mocks.sources = [repo, readonlySource];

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
    mocks.sources = [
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
    ];
    renderRail();
    expect(screen.getByRole('button', { name: /^compiler/ })).toHaveTextContent('compilerindexing');
    expect(screen.getByRole('button', { name: /^old-drive/ })).toHaveTextContent('old-drivemissing');
  });
});
