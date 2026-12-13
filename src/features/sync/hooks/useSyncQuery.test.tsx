import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  useConfigureSyncMutation,
  useDisconnectSyncMutation,
  useRegisterSyncDeviceMutation,
  useResolveSyncConflictMutation,
  useSyncConflictsQuery,
  useSyncNowMutation,
  useSyncStatusQuery,
} from './useSyncQuery';
import { syncApi, type SyncConflictDto, type SyncStatusDto } from '../api/client';

vi.mock('../api/client', () => ({
  syncApi: {
    getStatus: vi.fn(),
    configure: vi.fn(),
    registerDevice: vi.fn(),
    syncNow: vi.fn(),
    listConflicts: vi.fn(),
    resolveConflict: vi.fn(),
    disconnect: vi.fn(),
  },
}));

const BASE_STATUS: SyncStatusDto = {
  configured: true,
  registered: true,
  serverUrl: 'https://sync.lattice.test',
  deviceId: '11111111-1111-4111-8111-111111111111',
  deviceName: 'MacBook Pro',
  hasBearerToken: true,
  hasPassphrase: true,
  registeredAt: '2026-12-13T00:00:00Z',
  lastSyncedAt: '2026-12-13T01:00:00Z',
  lastAckedSeq: 10,
  serverHighWatermarkSeq: 10,
  pendingOutboxCount: 0,
  pendingConflictsCount: 0,
  syncedDocumentsCount: 4,
  lastError: null,
  remoteReachable: true,
};

const SAMPLE_CONFLICT: SyncConflictDto = {
  id: 42,
  path: 'notes/project-alpha',
  serverVersion: 3,
  incomingBaseVersion: 1,
  status: 'pending',
  localTitle: 'Local Draft',
  localContent: 'Local body',
  remoteTitle: 'Remote Draft',
  remoteContent: 'Remote body',
  createdAt: '2026-12-13T01:05:00Z',
  resolvedAt: null,
};

function createWrapper() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}

describe('useSyncQuery hooks', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('fetches sync status and conflicts cleanly', async () => {
    vi.mocked(syncApi.getStatus).mockResolvedValue({ ok: true, data: BASE_STATUS });
    vi.mocked(syncApi.listConflicts).mockResolvedValue({ ok: true, data: [SAMPLE_CONFLICT] });

    const wrapper = createWrapper();
    const statusHook = renderHook(() => useSyncStatusQuery(false), { wrapper });
    const conflictsHook = renderHook(() => useSyncConflictsQuery(false, true), { wrapper });

    await waitFor(() => expect(statusHook.result.current.isSuccess).toBe(true));
    await waitFor(() => expect(conflictsHook.result.current.isSuccess).toBe(true));

    expect(statusHook.result.current.data?.deviceName).toBe('MacBook Pro');
    expect(conflictsHook.result.current.data).toHaveLength(1);
    expect(syncApi.getStatus).toHaveBeenCalledWith(false);
    expect(syncApi.listConflicts).toHaveBeenCalledWith(false);
  });

  it('propagates API errors from queries and mutations', async () => {
    vi.mocked(syncApi.getStatus).mockResolvedValue({ ok: false, error: 'keychain locked' });
    vi.mocked(syncApi.syncNow).mockResolvedValue({ ok: false, error: 'server unreachable' });

    const wrapper = createWrapper();
    const statusHook = renderHook(() => useSyncStatusQuery(), { wrapper });
    await waitFor(() => expect(statusHook.result.current.isError).toBe(true));
    expect(statusHook.result.current.error?.message).toBe('keychain locked');

    const syncHook = renderHook(() => useSyncNowMutation(), { wrapper });
    await expect(syncHook.result.current.mutateAsync()).rejects.toThrow('server unreachable');
  });

  it('executes configure, register, syncNow, resolveConflict, and disconnect mutations', async () => {
    vi.mocked(syncApi.configure).mockResolvedValue({ ok: true, data: BASE_STATUS });
    vi.mocked(syncApi.registerDevice).mockResolvedValue({ ok: true, data: BASE_STATUS });
    vi.mocked(syncApi.syncNow).mockResolvedValue({
      ok: true,
      data: {
        pushedCount: 2,
        pulledCount: 3,
        conflictsDetected: 0,
        lastAckedSeq: 15,
        serverHighWatermarkSeq: 15,
        syncedAt: '2026-12-13T02:00:00Z',
      },
    });
    vi.mocked(syncApi.resolveConflict).mockResolvedValue({
      ok: true,
      data: { ...SAMPLE_CONFLICT, status: 'resolved_local', resolvedAt: '2026-12-13T02:01:00Z' },
    });
    vi.mocked(syncApi.disconnect).mockResolvedValue({
      ok: true,
      data: { ...BASE_STATUS, configured: false, registered: false, serverUrl: null },
    });

    const wrapper = createWrapper();
    const configure = renderHook(() => useConfigureSyncMutation(), { wrapper });
    const register = renderHook(() => useRegisterSyncDeviceMutation(), { wrapper });
    const syncNow = renderHook(() => useSyncNowMutation(), { wrapper });
    const resolve = renderHook(() => useResolveSyncConflictMutation(), { wrapper });
    const disconnect = renderHook(() => useDisconnectSyncMutation(), { wrapper });

    await configure.result.current.mutateAsync({
      serverUrl: 'https://sync.lattice.test',
      deviceName: 'MacBook Pro',
      bearerToken: 'token-12345678901234567890123456789012',
      passphrase: 'strong-passphrase',
    });
    await register.result.current.mutateAsync();
    const run = await syncNow.result.current.mutateAsync();
    expect(run.pushedCount).toBe(2);
    expect(run.pulledCount).toBe(3);

    const resolved = await resolve.result.current.mutateAsync({
      conflictId: 42,
      resolution: 'resolved_local',
      mergedTitle: null,
      mergedContent: null,
    });
    expect(resolved.status).toBe('resolved_local');

    const disconnected = await disconnect.result.current.mutateAsync();
    expect(disconnected.configured).toBe(false);
  });
});
