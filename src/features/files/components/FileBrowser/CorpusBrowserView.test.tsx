import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type { CorpusEntryDto, CorpusSearchHitDto, CorpusSourceDto } from '@/features/corpus';

import { CorpusBrowserView } from './CorpusBrowserView';

// Simulates TanStack Virtual v3.13.19's real index-based size cache: sizes are
// recomputed only when `count` changes or `measure()` is explicitly invoked.
vi.mock('@tanstack/react-virtual', async () => {
  const React = await import('react');
  return {
    useVirtualizer: ({
      count,
      estimateSize,
      getItemKey,
    }: {
      count: number;
      estimateSize: (i: number) => number;
      getItemKey?: (i: number) => string | number;
    }) => {
      const [, bump] = React.useState(0);
      const cacheRef = React.useRef<{ count: number; sizes: number[] }>({ count: -1, sizes: [] });
      if (cacheRef.current.count !== count) {
        cacheRef.current = {
          count,
          sizes: Array.from({ length: count }, (_, index) => estimateSize(index)),
        };
      }
      const measure = React.useCallback(() => {
        cacheRef.current = { count: -1, sizes: [] };
        bump((n) => n + 1);
      }, []);
      let start = 0;
      const items = Array.from({ length: count }, (_, index) => {
        const size = cacheRef.current.sizes[index] ?? estimateSize(index);
        const key = getItemKey ? getItemKey(index) : index;
        const item = { index, key, start, size };
        start += size;
        return item;
      });
      return {
        getVirtualItems: () => items,
        getTotalSize: () => start,
        measure,
      };
    },
  };
});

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
        truncated: false,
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

  it('preserves loaded list rows and shows inline Retry when page 2 fails', async () => {
    const first = fileEntry('a/first.ts');
    const second = fileEntry('b/second.ts');
    mocks.corpusListEntries
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: '',
          entries: [first],
          nextCursor: 'a/first.ts',
          totalEstimate: 2,
        },
      })
      .mockResolvedValueOnce({ ok: false, error: 'Transient disk error' })
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: '',
          entries: [second],
          nextCursor: null,
          totalEstimate: 2,
        },
      });

    renderView({ viewMode: 'list' });

    expect(await screen.findByText('first.ts')).toBeInTheDocument();
    expect(await screen.findByText('Could not load more files.')).toBeInTheDocument();
    // Page 1 remains visible — full-pane error did not wipe it.
    expect(screen.getByText('first.ts')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('second.ts')).toBeInTheDocument();
    expect(screen.getByText('first.ts')).toBeInTheDocument();
  });

  it('preserves search hits with inline Retry on load-more failure and renders truncation notice', async () => {
    const hit1: CorpusSearchHitDto = {
      sourceId: 'explorer:abc',
      path: 'src/one.rs',
      name: 'one.rs',
      language: 'rust',
      startLine: 1,
      endLine: 2,
      snippet: 'fn first_hit() {}',
      score: 0.9,
      matchKind: 'lexical',
    };
    const hit2: CorpusSearchHitDto = {
      sourceId: 'explorer:abc',
      path: 'src/two.rs',
      name: 'two.rs',
      language: 'rust',
      startLine: 4,
      endLine: 5,
      snippet: 'fn second_hit() {}',
      score: 0.7,
      matchKind: 'lexical',
    };

    mocks.corpusSearchSource
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          hits: [hit1],
          nextCursor: 'c:1',
          indexState: 'indexed',
          truncated: false,
        },
      })
      .mockResolvedValueOnce({ ok: false, error: 'Search timeout' })
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          hits: [hit2],
          nextCursor: null,
          indexState: 'indexed',
          truncated: true,
        },
      });

    renderView({ searchQuery: 'hit' });

    expect(await screen.findByText('fn first_hit() {}')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Load more results' }));

    expect(await screen.findByText('Could not load more results.')).toBeInTheDocument();
    expect(screen.getByText('fn first_hit() {}')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('fn second_hit() {}')).toBeInTheDocument();
    expect(screen.getByText('fn first_hit() {}')).toBeInTheDocument();
    expect(
      screen.getByText('Showing top results. Refine your query to narrow further.'),
    ).toBeInTheDocument();
  });

  it('preserves tree rows and shows inline Retry when root load-more fails', async () => {
    mocks.corpusListEntries
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: '',
          entries: [fileEntry('README.md', { extension: 'md', language: 'markdown' })],
          nextCursor: 'f:README.md',
          totalEstimate: 2,
        },
      })
      .mockResolvedValueOnce({ ok: false, error: 'Busy index' })
      .mockResolvedValueOnce({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: '',
          entries: [fileEntry('zeta.txt', { extension: 'txt', language: null })],
          nextCursor: null,
          totalEstimate: 2,
        },
      });

    renderView({ viewMode: 'tree' });

    expect(await screen.findByText('README.md')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Load more…' }));

    expect(await screen.findByText('Could not load more items.')).toBeInTheDocument();
    expect(screen.getByText('README.md')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('zeta.txt')).toBeInTheDocument();
    expect(screen.getByText('README.md')).toBeInTheDocument();
  });

  it('re-measures tree row offsets when a single-file folder transitions from loading (34px) to file (56px)', async () => {
    let resolveSubdir!: (value: unknown) => void;
    const subdirPromise = new Promise((resolve) => {
      resolveSubdir = resolve;
    });

    mocks.corpusListEntries.mockImplementation((req: { parentPath: string }) => {
      if (req.parentPath === '') {
        return Promise.resolve({
          ok: true,
          data: {
            sourceId: 'explorer:abc',
            parentPath: '',
            entries: [
              dirEntry('src', 1),
              fileEntry('README.md', { extension: 'md', language: 'markdown' }),
            ],
            nextCursor: null,
            totalEstimate: 2,
          },
        });
      }
      return subdirPromise;
    });

    renderView({ viewMode: 'tree' });

    const srcDirButton = await screen.findByRole('button', { name: /src/ });
    const getRowOffset = (label: string) => {
      const node = screen.getByText(label);
      let el: HTMLElement | null = node;
      while (el && !el.style.transform.includes('translateY(')) {
        el = el.parentElement;
      }
      return el?.style.transform ?? '';
    };

    // Expand `src` -> rows become [dir:src (34px), loading:src (34px), file:README.md (56px)].
    fireEvent.click(srcDirButton);
    expect(await screen.findByText('Loading…')).toBeInTheDocument();
    expect(getRowOffset('README.md')).toBe('translateY(68px)');

    // Resolve `src` with a single file -> row count stays 3, but index 1 grows 34px -> 56px.
    await act(async () => {
      resolveSubdir({
        ok: true,
        data: {
          sourceId: 'explorer:abc',
          parentPath: 'src',
          entries: [fileEntry('src/main.rs', { extension: 'rs', language: 'rust' })],
          nextCursor: null,
          totalEstimate: 1,
        },
      });
    });

    expect(await screen.findByText('main.rs')).toBeInTheDocument();
    await waitFor(() => {
      expect(getRowOffset('README.md')).toBe('translateY(90px)');
    });
  });
});
