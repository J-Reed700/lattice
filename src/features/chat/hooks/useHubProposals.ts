import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi, type ApiClient } from '@/contexts/ApiContext';
import type { HubProposalDecisionDto, HubProposalDto } from '@/lib/bindings';

export const hubProposalKeys = {
  all: ['hubProposals'] as const,
  list: (state: string | null) => ['hubProposals', state] as const,
};

/**
 * Fetches queued hub proposals from the given API client.
 * Returns `[]` cleanly when `hubListProposals` is absent (e.g. partial API
 * mocks in unrelated component tests or environments without the hub plugin).
 */
export async function fetchHubProposals(
  api: Partial<ApiClient>,
  state: string | null = 'pending',
  limit: number | null = null,
): Promise<HubProposalDto[]> {
  const listFn = api.hubListProposals;
  if (typeof listFn !== 'function') return [];
  const result = await listFn(state, limit);
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

async function acceptHubProposal(
  proposalId: string,
  api: Partial<ApiClient>,
): Promise<HubProposalDecisionDto> {
  const acceptFn = api.hubAcceptProposal;
  if (typeof acceptFn !== 'function') {
    throw new Error('Proposal review is unavailable in this environment.');
  }
  const result = await acceptFn(proposalId);
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

async function rejectHubProposal(
  proposalId: string,
  api: Partial<ApiClient>,
): Promise<HubProposalDecisionDto> {
  const rejectFn = api.hubRejectProposal;
  if (typeof rejectFn !== 'function') {
    throw new Error('Proposal review is unavailable in this environment.');
  }
  const result = await rejectFn(proposalId);
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

/** Pending Memory Hub proposals, polled while the memory panel is open. */
export function useHubProposalsQuery(isOpen: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: hubProposalKeys.list('pending'),
    enabled: isOpen,
    refetchInterval: isOpen ? 5000 : false,
    retry: false,
    queryFn: () => fetchHubProposals(api, 'pending', null),
  });
}

/**
 * Accepts a pending proposal into the memory ledger and refreshes both the
 * proposal queue and memory views so accepted facts appear immediately.
 */
export function useAcceptHubProposalMutation() {
  const api = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (proposalId: string) => acceptHubProposal(proposalId, api),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: hubProposalKeys.all }),
        queryClient.invalidateQueries({ queryKey: ['conversationMemory'] }),
        queryClient.invalidateQueries({ queryKey: ['conversationKnowledge'] }),
      ]);
    },
  });
}

/** Rejects a pending proposal and refreshes the proposal queue. */
export function useRejectHubProposalMutation() {
  const api = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (proposalId: string) => rejectHubProposal(proposalId, api),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubProposalKeys.all });
    },
  });
}
