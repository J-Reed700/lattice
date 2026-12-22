import {
  useInfiniteQuery,
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type {
  MemoryBulkCommandRequestDto,
  MemoryCatalogPageDto,
  MemoryCatalogRequestDto,
  MemoryCommandRequestDto,
  MemoryCreateRequestDto,
} from '@/lib/bindings';

export const memoryKeys = {
  all: ['memory'] as const,
  catalog: (filter: Omit<MemoryCatalogRequestDto, 'cursor'>) =>
    ['memory', 'catalog', filter] as const,
  counts: () => ['memory', 'counts'] as const,
  detail: (memoryId: string | null) => ['memory', 'detail', memoryId] as const,
  command: () => ['memory', 'command'] as const,
};

/**
 * Invalidates every view of a memory: the Memory page, the in-chat drawers, and
 * who outside Lattice can read it.
 */
export async function invalidateAllMemoryQueries(queryClient: QueryClient): Promise<void> {
  await Promise.all([
    queryClient.invalidateQueries({ queryKey: memoryKeys.all }),
    queryClient.invalidateQueries({ queryKey: ['conversationMemory'] }),
    queryClient.invalidateQueries({ queryKey: ['conversationKnowledge'] }),
    queryClient.invalidateQueries({ queryKey: ['hubProposals'] }),
    queryClient.invalidateQueries({ queryKey: ['hub', 'vaults'] }),
    queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] }),
  ]);
}

export function useMemoryCatalogInfiniteQuery(
  filter: Omit<MemoryCatalogRequestDto, 'cursor'>,
  enabled = true,
) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: memoryKeys.catalog(filter),
    enabled,
    initialPageParam: null as string | null,
    queryFn: async ({ pageParam }): Promise<MemoryCatalogPageDto> => {
      const fn = api.memoryListCatalog;
      if (typeof fn !== 'function') {
        return { items: [], nextCursor: null };
      }
      const res = await fn({
        ...filter,
        cursor: pageParam,
      });
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
  });
}

export function useMemorySummaryCountsQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: memoryKeys.counts(),
    enabled,
    queryFn: async () => {
      const fn = api.memoryGetSummaryCounts;
      if (typeof fn !== 'function') {
        return {
          active: 0,
          personal: 0,
          needsVerification: 0,
          expiringSoon: 0,
          archived: 0,
          bySpace: [],
        };
      }
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useMemoryDetailQuery(memoryId: string | null) {
  const api = useApi();
  return useQuery({
    queryKey: memoryKeys.detail(memoryId),
    enabled: memoryId !== null,
    queryFn: async () => {
      if (!memoryId) throw new Error('Memory ID required');
      const fn = api.memoryGetDetail;
      if (typeof fn !== 'function') throw new Error('Memory detail unavailable');
      const res = await fn(memoryId);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

/** True while any change to a memory is running, whichever part of the page started it. */
export function useIsMemoryCommandRunning(): boolean {
  return useIsMutating({ mutationKey: memoryKeys.command() }) > 0;
}

export function useMemoryMutations() {
  const api = useApi();
  const queryClient = useQueryClient();

  const create = useMutation({
    mutationFn: async (request: MemoryCreateRequestDto) => {
      const fn = api.memoryCreate;
      if (typeof fn !== 'function') throw new Error('Memory creation unavailable');
      const res = await fn(request);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSuccess: async () => {
      await invalidateAllMemoryQueries(queryClient);
    },
  });

  // Refreshed after a failure too: the memory may have changed elsewhere, and a
  // long bulk action may have saved part of its work.
  const applyCommand = useMutation({
    mutationKey: memoryKeys.command(),
    mutationFn: async (request: MemoryCommandRequestDto) => {
      const fn = api.memoryApplyCommand;
      if (typeof fn !== 'function') throw new Error('Memory update unavailable');
      const res = await fn(request);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSettled: async () => {
      await invalidateAllMemoryQueries(queryClient);
    },
  });

  const bulkCommand = useMutation({
    mutationKey: memoryKeys.command(),
    mutationFn: async (request: MemoryBulkCommandRequestDto) => {
      const fn = api.memoryBulkCommand;
      if (typeof fn !== 'function') throw new Error('Bulk memory update unavailable');
      const res = await fn(request);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSettled: async () => {
      await invalidateAllMemoryQueries(queryClient);
    },
  });

  return { create, applyCommand, bulkCommand };
}
