import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { corpusKeys } from '@/features/corpus/api/queries';
import { applyFolderChange, useExplorerFolderMutations } from '@/features/explorer/api/queries';
import { saveFile } from '@/features/file-edit/api/saveFile';
import { useBufferStore } from '@/features/file-edit/stores/bufferStore';
import { useAddToLibrary } from '@/features/files/hooks/useAddToLibrary';
import { useLibraryDocumentActions } from '@/features/files/hooks/useLibraryDocumentActions';
import { useRenameDocument } from '@/features/files/hooks/useRenameDocument';
import { useWebImport } from '@/features/files/hooks/useWebImport';

const ok = <T,>(data: T) => ({ ok: true as const, data });

function makeEnv(apiOverrides: Record<string, unknown> = {}) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  queryClient.setQueryData(corpusKeys.sources, { sources: [], providerErrors: [] });
  queryClient.setQueryData(corpusKeys.entries('library'), { pages: [], pageParams: [] });
  const invalidateSpy = vi.spyOn(queryClient, 'invalidateQueries');
  const api = {
    explorerSaveFile: vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'fp-2' })),
    explorerFolderRename: vi.fn().mockResolvedValue(ok(null)),
    explorerFolderRemove: vi.fn().mockResolvedValue(ok(0)),
    indexFile: vi.fn().mockResolvedValue(ok(null)),
    startIndexing: vi.fn().mockResolvedValue(ok(null)),
    renameDocument: vi.fn().mockResolvedValue(ok({ documentId: 'd1', fileName: 'Renamed.md' })),
    ingestWebUrl: vi.fn().mockResolvedValue(ok({ documentId: 'w1' })),
    deleteDocument: vi.fn().mockResolvedValue(ok(null)),
    ...apiOverrides,
  } as unknown as ApiClient;
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={api}>
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    </ApiProvider>
  );
  return { api, queryClient, invalidateSpy, wrapper };
}

describe('corpusKeys cache invalidation', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useBufferStore.setState({ buffers: {} });
  });

  it('invalidates corpusKeys.all when saving a file in Explorer', async () => {
    const { api, queryClient, invalidateSpy } = makeEnv();
    useBufferStore.getState().start('/repo', 'src/app.ts', { text: 'v1', fingerprint: 'fp-1' });

    const saved = await saveFile({ api, queryClient }, '/repo', 'src/app.ts', 'v2');

    expect(saved).toEqual({ kind: 'saved', fingerprint: 'fp-2' });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });
  });

  it('invalidates corpusKeys.all on Explorer folder mutations and watcher folder-change events', async () => {
    const { queryClient, invalidateSpy, wrapper } = makeEnv();
    const { result } = renderHook(() => useExplorerFolderMutations(), { wrapper });

    await act(async () => {
      await result.current.rename.mutateAsync({ root: '/repo', name: 'Renamed Repo' });
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });

    invalidateSpy.mockClear();
    applyFolderChange(queryClient, {
      root: '/repo',
      indexRoot: '/repo',
      state: 'ready',
      filesTotal: 5,
      filesIndexed: 5,
      passagesTotal: 10,
      passagesEmbedded: 10,
      passagesPerSecond: null,
      etaSeconds: null,
      message: null,
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });
  });

  it('invalidates corpusKeys.all on Library add, rename, delete, and web import', async () => {
    const { invalidateSpy, wrapper } = makeEnv();

    const addHook = renderHook(() => useAddToLibrary(), { wrapper });
    await act(async () => {
      await addHook.result.current.indexFile('/docs/a.md');
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });

    invalidateSpy.mockClear();
    await act(async () => {
      await addHook.result.current.indexFolder('/docs');
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });

    invalidateSpy.mockClear();
    const renameHook = renderHook(() => useRenameDocument(), { wrapper });
    await act(async () => {
      await renameHook.result.current('d1', 'Renamed.md');
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });

    invalidateSpy.mockClear();
    const webHook = renderHook(() => useWebImport(), { wrapper });
    await act(async () => {
      await webHook.result.current.importPage('https://example.com/article');
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });

    invalidateSpy.mockClear();
    const actionsHook = renderHook(() => useLibraryDocumentActions(), { wrapper });
    await act(async () => {
      await actionsHook.result.current.deleteDocuments.mutateAsync({ ids: ['d1'] });
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: corpusKeys.all });
  });
});
