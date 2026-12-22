import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/**
 * Thin IPC wrappers for the Memory Hub Control Plane (`hub` plugin).
 *
 * Uses `apiCall` (never raw `invoke()`) and type-only `@/lib/bindings` imports
 * so the initial entry bundle carries zero runtime overhead.
 */
export const hubApi = {
  /** Lists one keyset-paginated page of queued memory proposals (defaults to `"pending"` on the backend). */
  listProposals: (
    state?: string | null,
    limit?: number | null,
    cursor?: string | null,
  ): Promise<ApiResult<Wire.HubProposalPageDto>> =>
    apiCall('hub_list_proposals', {
      state: state ?? null,
      limit: limit ?? null,
      cursor: cursor ?? null,
    }),

  pendingProposalCount: (): Promise<ApiResult<number>> =>
    apiCall('hub_pending_proposal_count'),

  acceptProposal: (
    proposalId: string,
  ): Promise<ApiResult<Wire.HubProposalDecisionDto>> =>
    apiCall('hub_accept_proposal', { proposalId }),

  rejectProposal: (
    proposalId: string,
  ): Promise<ApiResult<Wire.HubProposalDecisionDto>> =>
    apiCall('hub_reject_proposal', { proposalId }),

  acceptOwnerProposals: (): Promise<ApiResult<Wire.HubBulkAcceptProposalsDto>> =>
    apiCall('hub_accept_owner_proposals'),

  // Clients & Grants
  listClients: (): Promise<ApiResult<Wire.HubClientDto[]>> =>
    apiCall('hub_list_clients'),

  createClient: (
    request: Wire.HubCreateClientRequestDto,
  ): Promise<ApiResult<Wire.HubClientTokenResultDto>> =>
    apiCall('hub_create_client', { request }),

  updateClientGrant: (
    clientId: string,
    grant: Wire.HubGrantDto,
  ): Promise<ApiResult<null>> =>
    apiCall('hub_update_client_grant', { clientId, grant }),

  rotateClientToken: (
    clientId: string,
  ): Promise<ApiResult<Wire.HubClientTokenResultDto>> =>
    apiCall('hub_rotate_client_token', { clientId }),

  revokeClient: (clientId: string): Promise<ApiResult<boolean>> =>
    apiCall('hub_revoke_client', { clientId }),

  previewClientAccess: (
    grant: Wire.HubGrantDto,
  ): Promise<ApiResult<Wire.HubAccessMatrixPreviewDto>> =>
    apiCall('hub_preview_client_access', { grant }),

  previewMemoryAccess: (
    memoryId: string,
  ): Promise<ApiResult<Wire.HubClientMemoryVisibilityDto[]>> =>
    apiCall('hub_preview_memory_access', { memoryId }),

  // Vaults & Sensitivity
  listVaults: (): Promise<ApiResult<Wire.HubVaultsOverviewDto>> =>
    apiCall('hub_list_vaults'),

  previewSensitivityChange: (
    spaceId: string,
    nextSensitivity: string,
  ): Promise<ApiResult<Wire.HubSensitivityImpactDto>> =>
    apiCall('hub_preview_sensitivity_change', { spaceId, nextSensitivity }),

  /** Refused, with nothing changed, if a client not named here would gain access. */
  setSpaceSensitivity: (
    spaceId: string,
    sensitivity: string,
    confirmedGainingClientIds: string[],
  ): Promise<ApiResult<Wire.HubSensitivityImpactDto>> =>
    apiCall('hub_set_space_sensitivity', { spaceId, sensitivity, confirmedGainingClientIds }),

  setDefaultVaultSensitivity: (sensitivity: string): Promise<ApiResult<null>> =>
    apiCall('hub_set_default_vault_sensitivity', { sensitivity }),

  setUplinkSpace: (spaceId: string, enabled: boolean): Promise<ApiResult<null>> =>
    apiCall('hub_set_uplink_space', { spaceId, enabled }),

  // In-app Host & Spoke Sync
  getHostStatus: (): Promise<ApiResult<Wire.HubHostStatusDto>> =>
    apiCall('hub_get_host_status'),

  saveHostConfig: (
    request: Wire.HubSaveHostConfigRequestDto,
  ): Promise<ApiResult<Wire.HubHostStatusDto>> =>
    apiCall('hub_save_host_config', { request }),

  startHost: (): Promise<ApiResult<Wire.HubHostStatusDto>> =>
    apiCall('hub_start_host'),

  stopHost: (): Promise<ApiResult<Wire.HubHostStatusDto>> =>
    apiCall('hub_stop_host'),

  getSpokeStatus: (): Promise<ApiResult<Wire.HubSpokeStatusDto>> =>
    apiCall('hub_get_spoke_status'),

  saveSpokeConfig: (
    request: Wire.HubSaveSpokeConfigRequestDto,
  ): Promise<ApiResult<Wire.HubSpokeStatusDto>> =>
    apiCall('hub_save_spoke_config', { request }),

  testHubConnection: (
    hubUrl?: string | null,
    token?: string | null,
  ): Promise<ApiResult<Wire.HubConnectionTestResultDto>> =>
    apiCall('hub_test_hub_connection', { hubUrl: hubUrl ?? null, token: token ?? null }),

  uplinkDocument: (
    documentId: string,
    targetVault?: string | null,
  ): Promise<ApiResult<string>> =>
    apiCall('hub_uplink_document', { documentId, targetVault: targetVault ?? null }),

  startPullSync: (disconnect: boolean): Promise<ApiResult<string>> =>
    apiCall('hub_start_pull_sync', { disconnect }),

  // Audit, Provenance & Staging
  listAuditEntries: (
    query?: Wire.HubAuditQueryDto | null,
  ): Promise<ApiResult<Wire.HubAuditPageDto>> =>
    apiCall('hub_list_audit_entries', { query: query ?? null }),

  /** Asks where to save, then writes the matching entries. `null` means the user cancelled. */
  exportAuditJsonl: (
    query?: Wire.HubAuditQueryDto | null,
  ): Promise<ApiResult<number | null>> =>
    apiCall('hub_export_audit_jsonl', { query: query ?? null }),

  getDocumentProvenance: (
    documentId: string,
  ): Promise<ApiResult<Wire.HubDocumentProvenanceDto | null>> =>
    apiCall('hub_get_document_provenance', { documentId }),

  getStagingStatus: (): Promise<ApiResult<Wire.HubStagingStatusDto>> =>
    apiCall('hub_get_staging_status'),

  sweepStagedBlobs: (): Promise<ApiResult<number>> =>
    apiCall('hub_sweep_staged_blobs'),
};

/**
 * Prefixed client facade registered into `vaultClients` (`src/lib/apiClients.ts`).
 */
export const hubVaultClient = {
  hubListProposals: hubApi.listProposals,
  hubPendingProposalCount: hubApi.pendingProposalCount,
  hubAcceptProposal: hubApi.acceptProposal,
  hubRejectProposal: hubApi.rejectProposal,
  hubAcceptOwnerProposals: hubApi.acceptOwnerProposals,
  hubListClients: hubApi.listClients,
  hubCreateClient: hubApi.createClient,
  hubUpdateClientGrant: hubApi.updateClientGrant,
  hubRotateClientToken: hubApi.rotateClientToken,
  hubRevokeClient: hubApi.revokeClient,
  hubPreviewClientAccess: hubApi.previewClientAccess,
  hubPreviewMemoryAccess: hubApi.previewMemoryAccess,
  hubListVaults: hubApi.listVaults,
  hubPreviewSensitivityChange: hubApi.previewSensitivityChange,
  hubSetSpaceSensitivity: hubApi.setSpaceSensitivity,
  hubSetDefaultVaultSensitivity: hubApi.setDefaultVaultSensitivity,
  hubSetUplinkSpace: hubApi.setUplinkSpace,
  hubGetHostStatus: hubApi.getHostStatus,
  hubSaveHostConfig: hubApi.saveHostConfig,
  hubStartHost: hubApi.startHost,
  hubStopHost: hubApi.stopHost,
  hubGetSpokeStatus: hubApi.getSpokeStatus,
  hubSaveSpokeConfig: hubApi.saveSpokeConfig,
  hubTestHubConnection: hubApi.testHubConnection,
  hubUplinkDocument: hubApi.uplinkDocument,
  hubStartPullSync: hubApi.startPullSync,
  hubListAuditEntries: hubApi.listAuditEntries,
  hubExportAuditJsonl: hubApi.exportAuditJsonl,
  hubGetDocumentProvenance: hubApi.getDocumentProvenance,
  hubGetStagingStatus: hubApi.getStagingStatus,
  hubSweepStagedBlobs: hubApi.sweepStagedBlobs,
};
