import { vi } from 'vitest';

// Built per call, so no test can change what another one sees.
const defaultPullSyncStatus = () => ({
  state: 'idle' as const,
  hubUrl: null,
  docsComplete: false,
  memoriesComplete: false,
  disconnectOnComplete: false,
  docsSynced: 0,
  docsDeduped: 0,
  memoriesSynced: 0,
  memoriesDeduped: 0,
  lastError: null,
  completedAt: null,
});

const defaultHostStatus = () => ({
  state: 'stopped' as const,
  boundAddr: null,
  startedAt: null,
  error: null,
  enabled: false,
  autoStart: false,
  configuredBindAddr: '127.0.0.1:7420',
  allowHosts: [] as string[],
  allowOrigins: [] as string[],
  defaultVaultSensitivity: 'personal' as const,
});

const defaultSpokeStatus = () => ({
  role: 'hub' as const,
  hubUrl: null,
  hasCredential: false,
  memoryForwarding: 'off' as const,
  pullSync: defaultPullSyncStatus(),
});

/**
 * Default mock handlers for Memory Control Plane (`memory_*`) and Memory Hub
 * Control Plane (`hub_*`) IPC methods, kept in a dedicated module so
 * `latticeApiMock.ts` stays concise.
 */
export function createHubMemoryAPIMock() {
  return {
    hubAcceptOwnerProposals: vi.fn().mockResolvedValue({
      ok: true,
      data: { acceptedCount: 0, skippedCount: 0 },
    }),
    hubListClients: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    hubCreateClient: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        clientId: 'client_mock',
        name: 'Mock Client',
        token: 'mock-token',
        mcpEndpoint: 'http://127.0.0.1:7420/mcp',
      },
    }),
    hubUpdateClientGrant: vi.fn().mockResolvedValue({ ok: true, data: null }),
    hubRotateClientToken: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        clientId: 'client_mock',
        name: 'Mock Client',
        token: 'mock-rotated-token',
        mcpEndpoint: 'http://127.0.0.1:7420/mcp',
      },
    }),
    hubRevokeClient: vi.fn().mockResolvedValue({ ok: true, data: true }),
    hubPreviewClientAccess: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        vaults: [],
        unfiledCanRead: true,
        unfiledBlockReason: null,
        defaultVaultSensitivity: 'personal',
      },
    }),
    hubPreviewMemoryAccess: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    hubListVaults: vi.fn().mockResolvedValue({
      ok: true,
      data: { defaultVaultSensitivity: 'personal', vaults: [] },
    }),
    hubPreviewSensitivityChange: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        spaceId: 'space_general',
        currentSensitivity: 'personal',
        nextSensitivity: 'personal',
        gainingRead: [],
        losingRead: [],
      },
    }),
    hubSetSpaceSensitivity: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        spaceId: 'space_general',
        currentSensitivity: 'personal',
        nextSensitivity: 'sensitive',
        gainingRead: [],
        losingRead: [],
      },
    }),
    hubSetDefaultVaultSensitivity: vi.fn().mockResolvedValue({ ok: true, data: null }),
    hubSetUplinkSpace: vi.fn().mockResolvedValue({ ok: true, data: null }),
    hubGetHostStatus: vi.fn().mockResolvedValue({ ok: true, data: defaultHostStatus() }),
    hubSaveHostConfig: vi.fn().mockResolvedValue({ ok: true, data: defaultHostStatus() }),
    hubStartHost: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        ...defaultHostStatus(),
        state: 'running',
        boundAddr: '127.0.0.1:7420',
        startedAt: '2026-12-20T00:00:00Z',
        enabled: true,
      },
    }),
    hubStopHost: vi.fn().mockResolvedValue({ ok: true, data: defaultHostStatus() }),
    hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: defaultSpokeStatus() }),
    hubSaveSpokeConfig: vi.fn().mockResolvedValue({ ok: true, data: defaultSpokeStatus() }),
    hubTestHubConnection: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        reachable: true,
        authenticated: true,
        tools: ['search', 'read', 'recall'],
        message: 'OK',
      },
    }),
    hubUplinkDocument: vi.fn().mockResolvedValue({ ok: true, data: 'job_1' }),
    hubStartPullSync: vi.fn().mockResolvedValue({ ok: true, data: 'job_2' }),
    hubListAuditEntries: vi.fn().mockResolvedValue({
      ok: true,
      data: { entries: [], nextCursor: null },
    }),
    hubExportAuditJsonl: vi.fn().mockResolvedValue({ ok: true, data: 0 }),
    hubGetDocumentProvenance: vi.fn().mockResolvedValue({ ok: true, data: null }),
    hubGetStagingStatus: vi.fn().mockResolvedValue({
      ok: true,
      data: { blobCount: 0, totalBytes: 0, oldestUploadedAt: null },
    }),
    hubSweepStagedBlobs: vi.fn().mockResolvedValue({ ok: true, data: 0 }),
    memoryListCatalog: vi.fn().mockResolvedValue({
      ok: true,
      data: { items: [], nextCursor: null },
    }),
    memoryGetSummaryCounts: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        active: 0,
        personal: 0,
        needsVerification: 0,
        expiringSoon: 0,
        archived: 0,
        bySpace: [],
      },
    }),
    memoryGetDetail: vi.fn().mockResolvedValue({ ok: false, error: 'Not found' }),
    memoryCreate: vi.fn().mockResolvedValue({
      ok: true,
      data: { itemId: 'mem_mock' },
    }),
    memoryApplyCommand: vi.fn().mockResolvedValue({
      ok: true,
      data: { itemId: 'mem_mock' },
    }),
    memoryBulkCommand: vi.fn().mockResolvedValue({
      ok: true,
      data: { updatedCount: 0, skippedIds: [], failure: null },
    }),
  };
}
