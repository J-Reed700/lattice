import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type { CorpusEntryDto, CorpusSearchHitDto, CorpusSourceDto } from '@/features/corpus';

import { CorpusBrowserView } from './CorpusBrowserView';

// Virtualizer renders every row in jsdom when getVirtualItems is deterministically sized.
vi.mock('@tanstack/react-virtual', () => ({
  useVirtualizer: ({ count, estimateSize }: { count: number; estimateSize: (i: number) => number }) => {
    let start = 0;
    const items = Array.from({ length: count }, (_, index) => {
      const size = estimateSize(index);
      const item = { index, key: index, start, size };
      start += size;
      return item;
    });
    return {
      getVirtualItems: () => items,
      getTotalSize: () => start,
    };
  },
}));

const mocks = vi.hoisted(() => ({
  corpusListEntries: vi.fn(),
  corpusSearchSource: vi.fn(),
  corpusRevealEntry: vi.fn(),
}));

function makeApi(): ApiClient {
  return {
    corpusListEntries: mocks.corpusListEntries,
    corpusSearchSource: mocks.corpusSearchSource,
    corpusRevealEntry: mocks.corpusRevealEntry,
  } as unknown as ApiClient;
}

const makeSource = (overrides: Partial<CorpusSourceDto> = {}): CorpusSourceDto => ({
  id: 'explorer:abc',
  provider: 'explorer',
  name: 'lattice',
  displayPath: '~/Projects/lattice',
  rootPath: '/Users/ada/Projects/lattice',
  exists: true,
  pinned: false,
  entryCount: 3,
  lastActivityAt: '2026-12-10T00:00:00.000Z',
  indexStatus: {
    state: 'indexed',
    filesTotal: 3,
    filesIndexed: 3,
    passagesTotal: 20,
    passagesEmbedded: 20,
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

const fileEntry = (path: string, overrides: Partial<CorpusEntryDto> = {}): CorpusEntryDto => ({
  sourceId: 'explorer:abc',
  path,
  name: path.split('/').pop() ?? path,
  kind: 'file',
  sizeBytes: 2048,
  modifiedAt: '2026-12-10T12:00:00.000Z',
  language: 'typescript',
  extension: 'ts',
  childCount: null,
  embedded: true,
  ...overrides,
});

const dirEntry = (path: string, childCount = 4): CorpusEntryDto => ({
  sourceId: 'explorer:abc',
  path,
  name: path.split('/').pop() ?? path,
  kind: 'directory',
  sizeBytes: null,
  modifiedAt: null,
  language: null,
  extension: null,
  childCount,
  embedded: null,
});

function renderView(props: Partial<React.ComponentProps<typeof CorpusBrowserView>> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onEntryOpen = vi.fn();
  const onOpenInExplorer = vi.fn();
  render(
    <ApiProvider client={makeApi()}>
      <QueryClientProvider client={client}>
        <CorpusBrowserView
          source={makeSource()}
          viewMode="list"
          searchQuery=""
          sortField="name"
          sortOrder="asc"
          onEntryOpen={onEntryOpen}
          onOpenInExplorer={onOpenInExplorer}
          {...props}
        />
      </QueryClientProvider>
    </ApiProvider>,
  );
  return { onEntryOpen, onOpenInExplorer };
}

describe('CorpusBrowserView', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.corpusRevealEntry.mockResolvedValue({ ok: true, data: null });
  });

  it('renders virtualized list entries, opens Reader preview, and shows capability-gated context menu', async () => {
    const entry = fileEntry('src/app.ts');
    mocks.corpusListEntries.mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        parentPath: '',
        entries: [entry],
        nextCursor: null,
        totalEstimate: 1,
      },
    });

    const { onEntryOpen, onOpenInExplorer } = renderView({ viewMode: 'list' });

    expect(await screen.findByText('app.ts')).toBeInTheDocument();
    fireEvent.click(screen.getByText('app.ts'));
    expect(onEntryOpen).toHaveBeenCalledWith(expect.objectContaining({ id: 'explorer:abc' }), entry);

    // Context menu shows only capability-permitted actions (no Delete, Rename, Spaces, Collections)
    fireEvent.click(screen.getByRole('button', { name: 'Actions for app.ts' }));
    expect(screen.getByRole('menuitem', { name: 'Preview in Reader' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Open in Explorer' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Copy path' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Delete' })).not.toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Rename' })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('menuitem', { name: 'Open in Explorer' }));
    expect(onOpenInExplorer).toHaveBeenCalledWith('/Users/ada/Projects/lattice', 'src/app.ts');
  });

  it('lazily expands directories in tree mode without fetching collapsed subtrees', async () => {
    mocks.corpusListEntries.mockImplementation(async (req: { parentPath: string }) => {
      if (req.parentPath === '') {
        return {
          ok: true,
          data: {
            sourceId: 'explorer:abc',
            parentPath: '',
            entries: [dirEntry('src', 2), fileEntry('README.md', { extension: 'md', language: 'markdown' })],
            nextCursor: null,
            totalEstimate: 2,
          },
        };
      }
      return {
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: 'src',
          entries: [fileEntry('src/main.rs', { extension: 'rs', language: 'rust' })],
          nextCursor: null,
          totalEstimate: 1,
        },
      };
    });

    renderView({ viewMode: 'tree' });

    const srcDirButton = await screen.findByRole('button', { name: /src/ });
    expect(srcDirButton).toHaveAttribute('aria-expanded', 'false');
    expect(mocks.corpusListEntries).toHaveBeenCalledTimes(1);

    fireEvent.click(srcDirButton);
    expect(await screen.findByText('main.rs')).toBeInTheDocument();
    expect(mocks.corpusListEntries).toHaveBeenCalledWith(
      expect.objectContaining({ parentPath: 'src', mode: 'directory' }),
    );
  });

  it('renders isolated search hits with line range and opens in Explorer at line', async () => {
    const hit: CorpusSearchHitDto = {
      sourceId: 'explorer:abc',
      path: 'src/corpus.rs',
      name: 'corpus.rs',
      language: 'rust',
      startLine: 40,
      endLine: 45,
      snippet: 'pub struct CorpusSourceDto {',
      score: 0.92,
      matchKind: 'hybrid',
    };
    mocks.corpusSearchSource.mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        hits: [hit],
        nextCursor: null,
        indexState: 'indexed',
      },
    });

    const { onEntryOpen, onOpenInExplorer } = renderView({ searchQuery: 'CorpusSourceDto' });

    await waitFor(() => {
      expect(screen.getByText('pub struct CorpusSourceDto {')).toBeInTheDocument();
    });
    expect(screen.getByText('L40–L45')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Open corpus.rs in Explorer at L40–L45' }));
    expect(onOpenInExplorer).toHaveBeenCalledWith('/Users/ada/Projects/lattice', 'src/corpus.rs', 40);

    fireEvent.click(screen.getByText('pub struct CorpusSourceDto {'));
    expect(onEntryOpen).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'explorer:abc' }),
      expect.objectContaining({ path: 'src/corpus.rs' }),
      hit,
    );
  });

  it('renders missing folder and unindexed empty states with capability-gated Open in Explorer CTA', () => {
    const { onOpenInExplorer } = renderView({
      source: makeSource({
        exists: true,
        entryCount: 0,
        indexStatus: { ...makeSource().indexStatus, state: 'notIndexed' },
      }),
    });

    expect(screen.getByText('This workspace has not been indexed yet.')).toBeInTheDocument();
    const openButtons = screen.getAllByRole('button', { name: 'Open in Explorer' });
    fireEvent.click(openButtons[0]);
    expect(onOpenInExplorer).toHaveBeenCalledWith('/Users/ada/Projects/lattice');
  });

  it('hides Open in Explorer button when capability is false', () => {
    mocks.corpusListEntries.mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'virtual:1',
        parentPath: '',
        entries: [],
        nextCursor: null,
        totalEstimate: 0,
      },
    });
    renderView({
      source: makeSource({
        id: 'virtual:1',
        rootPath: null,
        capabilities: { ...makeSource().capabilities, openInExplorer: false },
      }),
    });

    expect(screen.queryByRole('button', { name: 'Open in Explorer' })).not.toBeInTheDocument();
  });
});
