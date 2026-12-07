import { QueryClient, QueryCache, MutationCache } from '@tanstack/react-query';

import { diagnostics } from '../utils/diagnostics';


/**
 * React Query Client Configuration
 *
 * Configures the global QueryClient instance with optimized defaults for the Recall desktop app.
 *
 * **Configuration rationale**:
 * - `staleTime: 1000 * 60 * 5` (5 minutes) - Data considered fresh for 5 minutes to reduce unnecessary refetches
 * - `gcTime: 1000 * 60 * 30` (30 minutes) - Cache persists for 30 minutes after queries become inactive
 * - `retry: 3` - Retry failed requests up to 3 times with exponential backoff
 * - `refetchOnWindowFocus: false` - Don't refetch on window focus (desktop app behavior)
 * - `refetchOnReconnect: true` - Refetch when network reconnects (important for sync)
 * - `networkMode: 'always'` - The data is local, so going offline must not pause reads or saves
 *
 * @see https://tanstack.com/query/latest/docs/reference/QueryClient
 *
 * @example
 * ```tsx
 * import { QueryClientProvider } from '@tanstack/react-query';
 * import { queryClient } from './lib/queryClient';
 *
 * <QueryClientProvider client={queryClient}>
 *   <App />
 * </QueryClientProvider>
 * ```
 */
export const queryClient = new QueryClient({
  queryCache: new QueryCache({ onError: (error) => diagnostics.capture(error, 'Background query') }),
  mutationCache: new MutationCache({ onError: (error) => diagnostics.capture(error, 'Save operation') }),
  defaultOptions: {
    queries: {
      networkMode: 'always',

      // How long data is considered fresh (5 minutes)
      staleTime: 1000 * 60 * 5,

      // How long inactive queries are cached in memory (30 minutes)
      // Previously called 'cacheTime' in v4, renamed to 'gcTime' (garbage collection time) in v5
      gcTime: 1000 * 60 * 30,

      // Retry failed requests 3 times with exponential backoff
      retry: 3,

      // Retry delay function (exponential backoff: 1s, 2s, 4s)
      retryDelay: (attemptIndex) => Math.min(1000 * 2 ** attemptIndex, 30000),

      // Don't refetch on window focus (desktop app behavior)
      refetchOnWindowFocus: false,

      // Refetch when network reconnects (important for multi-device sync)
      refetchOnReconnect: true,

      // Revalidate stale or invalidated data when returning to a screen. Fresh
      // data still uses the cache. `false` also suppresses invalidated queries,
      // hiding changes completed in the background until the next poll.
      refetchOnMount: true,
    },
    mutations: {
      networkMode: 'always',

      // A failed response can follow a committed write. Only mutations with
      // durable idempotency guarantees may opt in to automatic retries.
      retry: false,
    },
  },
});

export const INDEXED_FOLDERS_QUERY_KEY = ['indexed-folders'] as const;
export const SETTINGS_QUERY_KEY = ['settings'] as const;
export const ACTIVE_MODELS_QUERY_KEY = ['active-models'] as const;
export const WORKSPACE_NOTES_QUERY_KEY = ['workspace-notes'] as const;
