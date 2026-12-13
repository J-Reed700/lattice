import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { createTestApi } from '@/tests/apiClient';

import { lensFixture, ok, reviewFixture, savedLensFixture } from '../../__tests__/fixtures';
import { gitReviewKeys } from '../keys';
import {
  useDeleteReviewLens,
  useLibraryDocuments,
  useReviewLenses,
  useSaveReviewLens,
  useSetReviewLens,
} from '../lenses';

let client: QueryClient;
let api: ApiClient;

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  api = createTestApi({});
});

describe('review lens queries and mutations', () => {
  it('loads saved review lenses', async () => {
    const saved = [savedLensFixture({ id: 'l1', name: 'Legal MSA' })];
    const gitReviewLenses = vi.fn().mockResolvedValue(ok(saved));
    api = createTestApi({ gitReviewLenses });

    const { result } = renderHook(() => useReviewLenses(), { wrapper });
    await waitFor(() => expect(result.current.data).toEqual(saved));
    expect(gitReviewLenses).toHaveBeenCalledTimes(1);
  });

  it('sets a review lens, writes the updated review into cache, and invalidates review lists', async () => {
    const lens = lensFixture({ kind: 'editorial' });
    const updated = reviewFixture({ id: 'r1', lens });
    const gitReviewSetLens = vi.fn().mockResolvedValue(ok(updated));
    api = createTestApi({ gitReviewSetLens });
    const spy = vi.spyOn(client, 'invalidateQueries');

    const { result } = renderHook(() => useSetReviewLens(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ reviewId: 'r1', lens });
    });

    expect(gitReviewSetLens).toHaveBeenCalledWith('r1', lens);
    expect(client.getQueryData(gitReviewKeys.review('r1'))).toEqual(updated);
    expect(spy).toHaveBeenCalledWith({ queryKey: gitReviewKeys.reviewLists, refetchType: 'active' });
  });

  it('saves and deletes custom lenses and invalidates the lenses cache', async () => {
    const saved = savedLensFixture({ id: 'l2', name: 'Peer Review', kind: 'research' });
    const gitReviewSaveLens = vi.fn().mockResolvedValue(ok(saved));
    const gitReviewDeleteLens = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSaveLens, gitReviewDeleteLens });
    const spy = vi.spyOn(client, 'invalidateQueries');

    const saveHook = renderHook(() => useSaveReviewLens(), { wrapper });
    await act(async () => {
      await saveHook.result.current.mutateAsync({
        name: 'Peer Review',
        kind: 'research',
        rubric: 'Check methodology and citations.',
      });
    });
    expect(gitReviewSaveLens).toHaveBeenCalledWith({
      name: 'Peer Review',
      kind: 'research',
      rubric: 'Check methodology and citations.',
    });
    expect(spy).toHaveBeenCalledWith({ queryKey: gitReviewKeys.lenses, refetchType: 'active' });

    const deleteHook = renderHook(() => useDeleteReviewLens(), { wrapper });
    await act(async () => {
      await deleteHook.result.current.mutateAsync('l2');
    });
    expect(gitReviewDeleteLens).toHaveBeenCalledWith('l2');
  });

  it('lists library documents when enabled and stays idle when disabled', async () => {
    const listAllDocuments = vi.fn().mockResolvedValue(ok([]));
    api = createTestApi({ listAllDocuments });

    renderHook(() => useLibraryDocuments(false), { wrapper });
    expect(listAllDocuments).not.toHaveBeenCalled();

    const { result } = renderHook(() => useLibraryDocuments(true), { wrapper });
    await waitFor(() => expect(result.current.data).toEqual([]));
    expect(listAllDocuments).toHaveBeenCalledTimes(1);
  });
});
