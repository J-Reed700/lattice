import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult, SystemStats } from '@/types';

export const healthApi = {
  /**
   * Initializes the SQLite database with required schema and tables.
   * Creates all necessary tables for documents, embeddings, tags, and metadata.
   * Should be called once on application startup.
   *
   * @returns Success message confirming database initialization
   */
  initializeDatabase: async (): Promise<ApiResult<string>> =>
    apiCall('initialize_database'),

  /**
   * Retrieves system statistics (DDD architecture).
   * Includes total documents, chunks, tags, and storage size.
   *
   * @returns System statistics object
   * Uses the current domain command.
   */
  getSystemStats: async (): Promise<ApiResult<SystemStats>> =>
    apiCall('get_system_stats'),

  /**
   * The newest lines of the backend's log file, oldest first, unredacted.
   *
   * @param limit - Lines to return; omitted returns every line the log files hold
   */
  getBackendLogs: async (limit?: number): Promise<ApiResult<Wire.BackendLogEntry[]>> =>
    apiCall('get_backend_logs', { limit: limit ?? null }),
};
