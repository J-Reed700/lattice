import { useCallback, useEffect, useState } from 'react';

import {
  queryOptions,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { VaultAPI, type ApiClient } from '@/lib/api';
import { unwrapApiResult } from '@/types/api/result';

import type {
  CorpusEntryPageDto,
  CorpusListMode,
  CorpusSearchPageDto,
  CorpusSortField,
  CorpusSortOrder,
  CorpusSourceDto,
  CorpusSourceId,
} from '../model/types';

/** Default batch/page size for cursor-streamed entry listings (never a total-item cap). */
export const CORPUS_ENTRIES_PAGE_SIZE = 200;

/** Default batch/page size for cursor-streamed directory children (never a total-item cap). */
export const CORPUS_DIRECTORY_PAGE_SIZE = 200;

/** Default batch/page size for cursor-streamed search hits (never a total-item cap). */
export const CORPUS_SEARCH_PAGE_SIZE = 50;

const SEARCH_DEBOUNCE_MS = 220;

export interface CorpusEntriesParams {
  parentPath?: string;
  mode?: CorpusListMode;
  query?: string | null;
  extension?: string | null;
  sortField?: CorpusSortField | null;
  sortOrder?: CorpusSortOrder | null;
  pageSize?: number;
}

export const corpusKeys = {
  all: ['corpus'] as const,
  sources: ['corpus', 'sources'] as const,
  sourceEntries: (sourceId: CorpusSourceId) => ['corpus', 'entries', sourceId] as const,
  entries: (sourceId: CorpusSourceId, params: CorpusEntriesParams = {}) =>
    [
      'corpus',
      'entries',
      sourceId,
      params.mode ?? 'flat',
      params.parentPath ?? '',
      params.query ?? '',
      params.extension ?? '',
      params.sortField ?? '',
      params.sortOrder ?? '',
    ] as const,
  dir: (sourceId: CorpusSourceId, parentPath: string) =>
    ['corpus', 'dir', sourceId, parentPath] as const,
  entry: (sourceId: CorpusSourceId, path: string) =>
    ['corpus', 'entry', sourceId, path] as const,
  search: (sourceId: CorpusSourceId, query: string, pathPrefix?: string | null) =>
    ['corpus', 'search', sourceId, query, pathPrefix ?? ''] as const,
};

export const corpusSourcesQueryOptions = (api: ApiClient = VaultAPI) =>
  queryOptions({
    queryKey: corpusKeys.sources,
    queryFn: async (): Promise<CorpusSourceDto[]> => {
      if (typeof api.corpusListSources !== 'function') {
        return [];
      }
      return unwrapApiResult(await api.corpusListSources());
    },
    staleTime: 15_000,
  });

/** Lists every available `CorpusSourceDto` across registered providers. */
export function useCorpusSourcesQuery() {
  const api = useApi();
  return useQuery(corpusSourcesQueryOptions(api));
}

/** Streams entries for a corpus source via cursor pagination (no arbitrary total cap). */
export function useCorpusEntriesInfiniteQuery(
  sourceId: CorpusSourceId | null | undefined,
  params: CorpusEntriesParams = {},
  options: { enabled?: boolean } = {},
) {
  const api = useApi();
  const activeSourceId = sourceId ?? '';
  const enabled = Boolean(activeSourceId) && (options.enabled ?? true);

  return useInfiniteQuery({
    queryKey: corpusKeys.entries(activeSourceId, params),
    initialPageParam: null as string | null,
    queryFn: async ({ pageParam }): Promise<CorpusEntryPageDto> =>
      unwrapApiResult(
        await api.corpusListEntries({
          sourceId: activeSourceId,
          parentPath: params.parentPath ?? '',
          mode: params.mode ?? 'flat',
          query: params.query ?? null,
          extension: params.extension ?? null,
          sortField: params.sortField ?? null,
          sortOrder: params.sortOrder ?? null,
          cursor: pageParam,
          pageSize: params.pageSize ?? CORPUS_ENTRIES_PAGE_SIZE,
        }),
      ),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled,
  });
}

/** Lazily loads a single directory level of a corpus source with cursor continuation. */
export function useCorpusDirectoryQuery(
  sourceId: CorpusSourceId | null | undefined,
  parentPath: string,
  options: { enabled?: boolean; pageSize?: number } = {},
) {
  const api = useApi();
  const activeSourceId = sourceId ?? '';
  const enabled = Boolean(activeSourceId) && (options.enabled ?? true);

  return useInfiniteQuery({
    queryKey: corpusKeys.dir(activeSourceId, parentPath),
    initialPageParam: null as string | null,
    queryFn: async ({ pageParam }): Promise<CorpusEntryPageDto> =>
      unwrapApiResult(
        await api.corpusListEntries({
          sourceId: activeSourceId,
          parentPath,
          mode: 'directory',
          query: null,
          extension: null,
          sortField: null,
          sortOrder: null,
          cursor: pageParam,
          pageSize: options.pageSize ?? CORPUS_DIRECTORY_PAGE_SIZE,
        }),
      ),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled,
  });
}

/** Debounced (220ms) cursor-paginated search scoped strictly to one corpus source. */
export function useCorpusSearchQuery(
  sourceId: CorpusSourceId | null | undefined,
  query: string,
  options: { enabled?: boolean; pathPrefix?: string | null; pageSize?: number; debounceMs?: number } = {},
) {
  const api = useApi();
  const trimmed = query.trim();
  const debounceMs = options.debounceMs ?? SEARCH_DEBOUNCE_MS;
  const [debouncedQuery, setDebouncedQuery] = useState(trimmed);

  useEffect(() => {
    if (!trimmed) {
      setDebouncedQuery('');
      return;
    }
    if (debounceMs <= 0) {
      setDebouncedQuery(trimmed);
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedQuery(trimmed);
    }, debounceMs);
    return () => window.clearTimeout(timer);
  }, [trimmed, debounceMs]);

  const activeSourceId = sourceId ?? '';
  const isDebouncing = trimmed !== debouncedQuery && trimmed.length > 0;
  const enabled = Boolean(activeSourceId) && debouncedQuery.length > 0 && (options.enabled ?? true);

  const result = useInfiniteQuery({
    queryKey: corpusKeys.search(activeSourceId, debouncedQuery, options.pathPrefix),
    initialPageParam: null as string | null,
    queryFn: async ({ pageParam }): Promise<CorpusSearchPageDto> =>
      unwrapApiResult(
        await api.corpusSearchSource({
          sourceId: activeSourceId,
          query: debouncedQuery,
          pathPrefix: options.pathPrefix ?? null,
          cursor: pageParam,
          pageSize: options.pageSize ?? CORPUS_SEARCH_PAGE_SIZE,
        }),
      ),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled,
  });

  return {
    ...result,
    debouncedQuery,
    isDebouncing,
  };
}

/** Reveals an entry in the OS file manager through the corpus plugin. */
export function useRevealCorpusEntryMutation() {
  const api = useApi();
  return useMutation({
    mutationFn: async ({ sourceId, path }: { sourceId: CorpusSourceId; path: string }) =>
      unwrapApiResult(await api.corpusRevealEntry(sourceId, path)),
  });
}

/** Invalidates corpus source listings and entries for refresh actions. */
export function useRefreshCorpusQueries() {
  const queryClient = useQueryClient();
  return useCallback(
    async (sourceId?: CorpusSourceId) => {
      await queryClient.invalidateQueries({ queryKey: corpusKeys.sources });
      if (sourceId) {
        await queryClient.invalidateQueries({ queryKey: corpusKeys.sourceEntries(sourceId) });
        await queryClient.invalidateQueries({ queryKey: ['corpus', 'dir', sourceId] });
        await queryClient.invalidateQueries({ queryKey: ['corpus', 'search', sourceId] });
      }
    },
    [queryClient],
  );
}
