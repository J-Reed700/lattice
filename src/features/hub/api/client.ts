import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/**
 * Thin IPC wrappers for the Memory Hub proposal review queue (`hub` plugin).
 *
 * Uses `apiCall` (never raw `invoke()`) and only type-imports `@/lib/bindings`,
 * keeping initial-bundle JS overhead at zero.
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

  /** Accepts a pending proposal and commits it atomically into the memory ledger. */
  acceptProposal: (
    proposalId: string,
  ): Promise<ApiResult<Wire.HubProposalDecisionDto>> =>
    apiCall('hub_accept_proposal', { proposalId }),

  /** Rejects a pending proposal without modifying the memory ledger. */
  rejectProposal: (
    proposalId: string,
  ): Promise<ApiResult<Wire.HubProposalDecisionDto>> =>
    apiCall('hub_reject_proposal', { proposalId }),
};

/**
 * Prefixed client facade registered into `vaultClients` (`src/lib/apiClients.ts`)
 * so `useApi()` / `ApiClient` consumers in other features (such as `chat`) can
 * invoke hub proposal commands without cross-feature imports.
 */
export const hubVaultClient = {
  hubListProposals: hubApi.listProposals,
  hubAcceptProposal: hubApi.acceptProposal,
  hubRejectProposal: hubApi.rejectProposal,
};
