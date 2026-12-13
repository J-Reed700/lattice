import type {
  SyncConfigureRequestDto,
  SyncConflictDto,
  SyncConflictResolutionDto,
  SyncResolveConflictRequestDto,
  SyncRunResultDto,
  SyncStatusDto,
} from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

export type {
  SyncConfigureRequestDto,
  SyncConflictDto,
  SyncConflictResolutionDto,
  SyncResolveConflictRequestDto,
  SyncRunResultDto,
  SyncStatusDto,
};

export const syncApi = {
  getStatus: async (queryRemote = false): Promise<ApiResult<SyncStatusDto>> =>
    apiCall('sync_get_status', { request: { queryRemote } }),

  configure: async (request: SyncConfigureRequestDto): Promise<ApiResult<SyncStatusDto>> =>
    apiCall('sync_configure', { request }),

  registerDevice: async (): Promise<ApiResult<SyncStatusDto>> =>
    apiCall('sync_register_device'),

  syncNow: async (): Promise<ApiResult<SyncRunResultDto>> =>
    apiCall('sync_now'),

  listConflicts: async (includeResolved = false): Promise<ApiResult<SyncConflictDto[]>> =>
    apiCall('sync_list_conflicts', { request: { includeResolved } }),

  resolveConflict: async (
    request: SyncResolveConflictRequestDto,
  ): Promise<ApiResult<SyncConflictDto>> =>
    apiCall('sync_resolve_conflict', { request }),

  disconnect: async (): Promise<ApiResult<SyncStatusDto>> =>
    apiCall('sync_disconnect'),
};
