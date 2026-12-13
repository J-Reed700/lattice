/**
 * React Query hooks for E2EE multi-device sync status, actions, and conflicts.
 */

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import {
  syncApi,
  type SyncConfigureRequestDto,
  type SyncConflictDto,
  type SyncResolveConflictRequestDto,
  type SyncRunResultDto,
  type SyncStatusDto,
} from '../api/client';

export const SYNC_STATUS_QUERY_KEY = ['sync', 'status'] as const;
export const SYNC_CONFLICTS_QUERY_KEY = ['sync', 'conflicts'] as const;

export function useSyncStatusQuery(queryRemote = false) {
  return useQuery<SyncStatusDto>({
    queryKey: [...SYNC_STATUS_QUERY_KEY, queryRemote],
    queryFn: async () => {
      const result = await syncApi.getStatus(queryRemote);
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    staleTime: 15_000,
  });
}

export function useSyncConflictsQuery(includeResolved = false, enabled = true) {
  return useQuery<SyncConflictDto[]>({
    queryKey: [...SYNC_CONFLICTS_QUERY_KEY, includeResolved],
    queryFn: async () => {
      const result = await syncApi.listConflicts(includeResolved);
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    enabled,
    staleTime: 10_000,
  });
}

export function useConfigureSyncMutation() {
  const queryClient = useQueryClient();

  return useMutation<SyncStatusDto, Error, SyncConfigureRequestDto>({
    mutationFn: async (request) => {
      const result = await syncApi.configure(request);
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    onSuccess: (status) => {
      queryClient.setQueryData([...SYNC_STATUS_QUERY_KEY, false], status);
      void queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
    },
  });
}

export function useRegisterSyncDeviceMutation() {
  const queryClient = useQueryClient();

  return useMutation<SyncStatusDto, Error, void>({
    mutationFn: async () => {
      const result = await syncApi.registerDevice();
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    onSuccess: (status) => {
      queryClient.setQueryData([...SYNC_STATUS_QUERY_KEY, false], status);
      void queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
    },
  });
}

export function useSyncNowMutation() {
  const queryClient = useQueryClient();

  return useMutation<SyncRunResultDto, Error, void>({
    mutationFn: async () => {
      const result = await syncApi.syncNow();
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: SYNC_CONFLICTS_QUERY_KEY });
    },
  });
}

export function useResolveSyncConflictMutation() {
  const queryClient = useQueryClient();

  return useMutation<SyncConflictDto, Error, SyncResolveConflictRequestDto>({
    mutationFn: async (request) => {
      const result = await syncApi.resolveConflict(request);
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: SYNC_CONFLICTS_QUERY_KEY });
    },
  });
}

export function useDisconnectSyncMutation() {
  const queryClient = useQueryClient();

  return useMutation<SyncStatusDto, Error, void>({
    mutationFn: async () => {
      const result = await syncApi.disconnect();
      if (!result.ok) {
        throw new Error(result.error);
      }
      return result.data;
    },
    onSuccess: (status) => {
      queryClient.setQueryData([...SYNC_STATUS_QUERY_KEY, false], status);
      void queryClient.invalidateQueries({ queryKey: SYNC_STATUS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: SYNC_CONFLICTS_QUERY_KEY });
    },
  });
}
