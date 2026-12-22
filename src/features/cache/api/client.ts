import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

export const cacheApi = {
  /** Clears all in-memory caches (search results, embeddings, etc.). */
  clearCache: async (): Promise<ApiResult<null>> =>
    apiCall('clear_cache'),
};
