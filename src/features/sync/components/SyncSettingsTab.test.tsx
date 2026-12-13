import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { toast } from '@/stores/toastStore';

import { SyncSettingsTab } from './SyncSettingsTab';
import { syncApi, type SyncConflictDto, type SyncStatusDto } from '../api/client';

vi.mock('@/stores/toastStore', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
  },
}));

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

const UNCONFIGURED_STATUS: SyncStatusDto = {
  configured: false,
  registered: false,
  serverUrl: null,
  deviceId: null,
  deviceName: null,
  hasBearerToken: false,
  hasPassphrase: false,
  registeredAt: null,
  lastSyncedAt: null,
  lastAckedSeq: 0,
  serverHighWatermarkSeq: 0,
  pendingOutboxCount: 0,
  pendingConflictsCount: 0,
  syncedDocumentsCount: 0,
  lastError: null,
  remoteReachable: null,
};

const CONFIGURED_STATUS: SyncStatusDto = {
  configured: true,
  registered: true,
  serverUrl: 'https://sync.lattice.test',
  deviceId: '22222222-2222-4222-8222-222222222222',
  deviceName: 'Studio Desktop',
  hasBearerToken: true,
  hasPassphrase: true,
  registeredAt: '2026-12-13T00:00:00Z',
  lastSyncedAt: '2026-12-13T01:30:00Z',
  lastAckedSeq: 12,
  serverHighWatermarkSeq: 14,
  pendingOutboxCount: 3,
  pendingConflictsCount: 1,
  syncedDocumentsCount: 18,
  lastError: null,
  remoteReachable: true,
};

const PENDING_CONFLICT: SyncConflictDto = {
  id: 9,
  path: 'notes/architecture',
  serverVersion: 4,
  incomingBaseVersion: 2,
  status: 'pending',
  localTitle: 'Architecture (Local)',
  localContent: 'Local notes content',
  remoteTitle: 'Architecture (Remote)',
  remoteContent: 'Remote notes content',
  createdAt: '2026-12-13T01:35:00Z',
  resolvedAt: null,
};

function renderTab() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return render(<SyncSettingsTab />, { wrapper });
}

describe('SyncSettingsTab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('validates and submits initial E2EE sync configuration', async () => {
    const user = userEvent.setup();
    vi.mocked(syncApi.getStatus).mockResolvedValue({ ok: true, data: UNCONFIGURED_STATUS });
    vi.mocked(syncApi.listConflicts).mockResolvedValue({ ok: true, data: [] });
    vi.mocked(syncApi.configure).mockResolvedValue({ ok: true, data: CONFIGURED_STATUS });

    renderTab();

    await waitFor(() => {
      expect(screen.getByText('Not Configured')).toBeInTheDocument();
    });

    // Submitting blank form shows inline validation
    await user.click(screen.getByRole('button', { name: 'Save Configuration' }));
    expect(screen.getByRole('alert')).toHaveTextContent('Sync server URL is required.');
    expect(syncApi.configure).not.toHaveBeenCalled();

    await user.type(screen.getByLabelText('Sync server URL'), 'https://sync.lattice.test');
    await user.type(screen.getByLabelText('Device name'), 'Studio Desktop');
    await user.type(
      screen.getByLabelText('Bearer token'),
      'bearer-token-value-that-is-at-least-32-characters-long',
    );
    await user.type(screen.getByLabelText('E2EE passphrase'), 'correct-horse-battery-staple');

    await user.click(screen.getByRole('button', { name: 'Save Configuration' }));

    await waitFor(() => {
      expect(syncApi.configure).toHaveBeenCalledWith({
        serverUrl: 'https://sync.lattice.test',
        deviceName: 'Studio Desktop',
        bearerToken: 'bearer-token-value-that-is-at-least-32-characters-long',
        passphrase: 'correct-horse-battery-staple',
      });
    });
    expect(toast.success).toHaveBeenCalledWith('Sync settings saved', expect.any(Object));
  });

  it('displays sync metrics, runs Sync Now, and resolves conflicts (keep local, keep remote, merge)', async () => {
    const user = userEvent.setup();
    vi.mocked(syncApi.getStatus).mockResolvedValue({ ok: true, data: CONFIGURED_STATUS });
    vi.mocked(syncApi.listConflicts).mockResolvedValue({ ok: true, data: [PENDING_CONFLICT] });
    vi.mocked(syncApi.syncNow).mockResolvedValue({
      ok: true,
      data: {
        pushedCount: 3,
        pulledCount: 1,
        conflictsDetected: 0,
        lastAckedSeq: 15,
        serverHighWatermarkSeq: 15,
        syncedAt: '2026-12-13T01:40:00Z',
      },
    });
    vi.mocked(syncApi.resolveConflict).mockResolvedValue({
      ok: true,
      data: { ...PENDING_CONFLICT, status: 'resolved_remote', resolvedAt: '2026-12-13T01:41:00Z' },
    });

    renderTab();

    await waitFor(() => {
      expect(screen.getByText('Registered')).toBeInTheDocument();
      expect(screen.getByText('notes/architecture')).toBeInTheDocument();
    });

    expect(screen.getByText(/Device ID: 22222222-2222-4222-8222-222222222222/)).toBeInTheDocument();

    // Trigger Sync Now
    await user.click(screen.getByRole('button', { name: 'Sync Now' }));
    await waitFor(() => {
      expect(syncApi.syncNow).toHaveBeenCalledTimes(1);
    });
    expect(toast.success).toHaveBeenCalledWith('Sync complete', {
      message: 'Pushed 3, pulled 1.',
    });

    // Expand conflict metadata and verify local/remote previews render
    await user.click(screen.getByRole('button', { name: 'Details' }));
    expect(screen.getByText('Local notes content')).toBeInTheDocument();
    expect(screen.getByText('Remote notes content')).toBeInTheDocument();

    // Resolve via Keep Remote
    await user.click(screen.getByRole('button', { name: 'Keep Remote' }));
    await waitFor(() => {
      expect(syncApi.resolveConflict).toHaveBeenCalledWith({
        conflictId: 9,
        resolution: 'resolved_remote',
        mergedTitle: null,
        mergedContent: null,
      });
    });

    // Open Merge editor and submit merged content
    await user.click(screen.getByRole('button', { name: 'Merge' }));
    const mergedTextarea = screen.getByLabelText('Merged content');
    await user.clear(mergedTextarea);
    await user.type(mergedTextarea, 'Final merged architecture notes');
    await user.click(screen.getByRole('button', { name: 'Save Merged Resolution' }));

    await waitFor(() => {
      expect(syncApi.resolveConflict).toHaveBeenLastCalledWith({
        conflictId: 9,
        resolution: 'resolved_merge',
        mergedTitle: 'Architecture (Local)',
        mergedContent: 'Final merged architecture notes',
      });
    });
  });

  it('confirms before disconnecting sync', async () => {
    const user = userEvent.setup();
    vi.mocked(syncApi.getStatus).mockResolvedValue({ ok: true, data: CONFIGURED_STATUS });
    vi.mocked(syncApi.listConflicts).mockResolvedValue({ ok: true, data: [] });
    vi.mocked(syncApi.disconnect).mockResolvedValue({ ok: true, data: UNCONFIGURED_STATUS });

    renderTab();

    await waitFor(() => {
      expect(screen.getByRole('button', { name: 'Disconnect' })).toBeInTheDocument();
    });

    await user.click(screen.getByRole('button', { name: 'Disconnect' }));
    expect(screen.getByText('Disconnect multi-device sync?')).toBeInTheDocument();

    const dialog = screen.getByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: /Disconnect/i }));

    await waitFor(() => {
      expect(syncApi.disconnect).toHaveBeenCalledTimes(1);
    });
    expect(toast.success).toHaveBeenCalledWith('Disconnected from sync server');
  });
});
