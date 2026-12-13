import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult, HealthStatus, SystemStats } from '@/types';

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
   * Performs a health check on the backend system (DDD architecture).
   * Verifies database connectivity, model availability, and system status.
   *
   * @returns Health status object with component statuses
   * Uses the current domain command.
   */
  healthCheck: async (): Promise<ApiResult<HealthStatus>> =>
    apiCall('health_check'),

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
   * Gets the application version from Cargo.toml.
   * Returns semantic version string for display and update checking.
   *
   * @returns Version string (e.g., "0.1.0")
   */
  getVersion: async (): Promise<ApiResult<string>> =>
    apiCall('get_version'),

  /**
   * The newest lines of the backend's log file, oldest first, unredacted.
   *
   * @param limit - Lines to return; omitted returns every line the log files hold
   */
  getBackendLogs: async (limit?: number): Promise<ApiResult<Wire.BackendLogEntry[]>> =>
    apiCall('get_backend_logs', { limit: limit ?? null }),

  /**
   * Structured Local AI Diagnostics ("Doctor") report covering hardware profile,
   * quantization tier, llama-server sidecar status, active chat & embedding
   * server connectivity, and vector index compatibility.
   */
  getLocalAiDiagnostics: async (): Promise<ApiResult<Wire.LocalAiDiagnostics>> =>
    apiCall('get_local_ai_diagnostics'),

  /**
   * Zero-restart self-healing recovery: clears stale sidecar/device/model caches,
   * reloads active embedding and chat models, hot-rebinds the vector index, and
   * returns a fresh diagnostics report.
   */
  reconnectLocalAi: async (): Promise<ApiResult<Wire.LocalAiDiagnostics>> =>
    apiCall('reconnect_local_ai'),
};
