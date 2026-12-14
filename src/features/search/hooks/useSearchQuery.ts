import { useQuery, type UseQueryOptions } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import VaultAPI, { type ApiClient } from '@/lib/api';
import { describeFailure } from '@/lib/errorHandling';
import { SETTINGS_QUERY_KEY } from '@/lib/queryClient';
import { type SearchResult } from '@/types';
import type { AppSettings } from '@/types/api/settings';

const DEFAULT_SEARCH_LIMIT = 20;

/** The command palette's live search: the ten best hybrid matches. */
export const quickSearchDocuments = (query: string, api: ApiClient = VaultAPI) =>
  api.searchDocuments({ query, limit: 10, searchMode: 'hybrid' });

export interface UseSearchQueryParams {
  query: string;
  mode: 'semantic' | 'keyword' | 'hybrid';
  limit?: number;
  pageCount?: number;
}

export const useSearchQuery = (
  params: UseSearchQueryParams,
  options?: Omit<UseQueryOptions<SearchResult[], Error>, 'queryKey' | 'queryFn'>
) => {
  const api = useApi();
  const hasGetSettings = typeof api.getSettings === 'function';
  const settingsQuery = useQuery<AppSettings>({
    queryKey: SETTINGS_QUERY_KEY,
    queryFn: async () => {
      const result = await api.getSettings();
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    enabled: hasGetSettings,
    staleTime: 60_000,
  });

  const configuredMax = settingsQuery.data?.search?.maxResults;
  const baseLimit =
    params.limit ??
    (typeof configuredMax === 'number' && Number.isFinite(configuredMax) && configuredMax > 0
      ? configuredMax
      : DEFAULT_SEARCH_LIMIT);
  const pageCount = Math.max(1, params.pageCount ?? 1);
  const effectiveLimit = baseLimit * pageCount;

  const query = useQuery<SearchResult[], Error>({
    queryKey: ['search', params.query, params.mode, effectiveLimit],
    queryFn: async () => {
      if (!params.query || params.query.trim().length === 0) {
        return [];
      }

      const result = await api.searchHybrid(
        params.query,
        effectiveLimit,
        params.mode
      );

      if (result.ok) {
        return result.data;
      }

      throw new Error(describeFailure(result) || 'Search failed');
    },
    enabled: params.query.trim().length > 0,
    placeholderData: (previousData, previousQuery) =>
      previousQuery?.queryKey[1] === params.query && previousQuery?.queryKey[2] === params.mode
        ? previousData
        : undefined,
    staleTime: 5 * 60 * 1000,
    ...options,
  });

  return {
    ...query,
    baseLimit,
    effectiveLimit,
  };
};
