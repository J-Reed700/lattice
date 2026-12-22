import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/lib/api';
import { deferred } from '@/tests/deferred';
import type { ClusterDto, ClusterProgressPayload, ClusterRunDto } from '@/types';

import { THEMES_QUERY_KEY, useClustersQuery, useRebuildProgress, useRebuildThemes } from './useClustersQuery';

const h = vi.hoisted(() => ({
  toast: { success: vi.fn(), error: vi.fn() },
  api: {
    listClusters: vi.fn<ApiClient['listClusters']>(),
    clusterVaultRun: vi.fn<ApiClient['clusterVaultRun']>(),
  },
}));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));
vi.mock('@/lib/api', () => ({ default: h.api, VaultAPI: h.api }));

const api = h.api;
let client: QueryClient;
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;

const cluster = (overrides: Partial<ClusterDto> = {}): ClusterDto => ({
  id: '1',
  label: 'Fermentation',
  description: null,
  memberCount: 3,
  sampleTitles: [],
  labelSource: 'llm',
  inheritedFromClusterId: null,
  memberDocumentIds: [],
  ...overrides,
});

const clusterRun = (clusterCount: number, noiseCount: number): ClusterRunDto => ({
  runId: 'run-1',
  ranAt: '2026-01-01T00:00:00.000Z',
  docCount: clusterCount + noiseCount,
  clusterCount,
  noiseCount,
  durationMs: 100,
  llmCalls: clusterCount,
});

describe('useClustersQuery', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  });

  it('lists themes only when enabled', async () => {
    const theme = cluster();
    api.listClusters.mockResolvedValue({ ok: true, data: [theme] });
    const { result, rerender } = renderHook(({ enabled }) => useClustersQuery(enabled), { wrapper, initialProps: { enabled: false } });
    expect(api.listClusters).not.toHaveBeenCalled();
    rerender({ enabled: true });
    await waitFor(() => expect(result.current.data).toEqual([theme]));
  });

  it('turns a refused list into an error', async () => {
    api.listClusters.mockResolvedValueOnce({ ok: false, error: 'no embeddings yet' });
    const { result } = renderHook(() => useClustersQuery(true), { wrapper });
    await waitFor(() => expect(result.current.error?.message).toBe('no embeddings yet'));
  });

  describe('useRebuildThemes', () => {
    const rebuild = async () => {
      const { result } = renderHook(() => useRebuildThemes(), { wrapper });
      await act(async () => { result.current.mutate(); });
      return result;
    };

    it.each([
      [clusterRun(0, 0), 'No themes found yet', undefined],
      [clusterRun(1, 0), '1 theme', undefined],
      [clusterRun(7, 1200), '7 themes', { message: `${(1200).toLocaleString()} documents didn't fit one.` }],
    ])('announces %j', async (run, title, options) => {
      vi.spyOn(client, 'invalidateQueries');
      api.clusterVaultRun.mockResolvedValueOnce({ ok: true, data: run });
      await rebuild();
      await waitFor(() => expect(h.toast.success).toHaveBeenCalledWith(title, options));
      expect(client.invalidateQueries).toHaveBeenCalledWith({ queryKey: THEMES_QUERY_KEY });
    });

    it('reports a run that failed', async () => {
      api.clusterVaultRun.mockResolvedValueOnce({ ok: false, error: 'too few documents' });
      await rebuild();
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't find themes", { message: 'too few documents' }));
    });
  });

  describe('useRebuildProgress', () => {
    it('reports the latest step while running and nothing once done', async () => {
      let emit!: (event: { payload: ClusterProgressPayload }) => void;
      const unlisten = vi.fn();
      vi.mocked(listen).mockImplementationOnce(async (_name, handler) => { emit = handler as never; return unlisten; });
      const { result, rerender, unmount } = renderHook(({ running }) => useRebuildProgress(running), { initialProps: { running: true } });
      await waitFor(() => expect(listen).toHaveBeenCalledWith('corpus-shape://progress', expect.any(Function)));
      expect(result.current).toBeNull();
      const progress: ClusterProgressPayload = { phase: 'clustering', current: 3, total: 10 };
      act(() => emit({ payload: progress }));
      expect(result.current).toEqual(progress);
      rerender({ running: false });
      expect(result.current).toBeNull();
      rerender({ running: true });
      expect(result.current).toBeNull();
      unmount();
      expect(unlisten).toHaveBeenCalled();
    });

    it('drops a subscription that lands after unmount', async () => {
      const subscribed = deferred<() => void>();
      const unlisten = vi.fn();
      vi.mocked(listen).mockReturnValueOnce(subscribed.promise as never);
      const { unmount } = renderHook(() => useRebuildProgress());
      unmount();
      await act(async () => { subscribed.resolve(unlisten); await subscribed.promise; });
      expect(unlisten).toHaveBeenCalled();
    });

    it('works without the event bridge', async () => {
      vi.mocked(listen).mockRejectedValueOnce(new Error('no bridge'));
      const { result } = renderHook(() => useRebuildProgress());
      await act(async () => {});
      expect(result.current).toBeNull();
    });
  });
});
