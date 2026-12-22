import { useCallback, useRef, useState } from 'react';

import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';

import { useApi, type ApiClient } from '@/contexts/ApiContext';
import type { HubProposalDecisionDto, HubProposalPageDto } from '@/lib/bindings';

export type HubProposalAction = 'accept' | 'reject';

export const DEFAULT_HUB_PROPOSALS_PAGE_SIZE = 50;

const EMPTY_PROPOSAL_PAGE: HubProposalPageDto = {
  items: [],
  nextCursor: null,
  totalPending: 0,
};

export const hubProposalKeys = {
  all: ['hubProposals'] as const,
  list: (state: string | null) => ['hubProposals', state] as const,
};

/**
 * Fetches one page of queued hub proposals from the given API client.
 * Returns an empty page cleanly when `hubListProposals` is absent (e.g. partial
 * API mocks in unrelated component tests or environments without the hub plugin).
 */
export async function fetchHubProposalsPage(
  api: Partial<ApiClient>,
  state: string | null = 'pending',
  limit: number | null = DEFAULT_HUB_PROPOSALS_PAGE_SIZE,
  cursor: string | null = null,
): Promise<HubProposalPageDto> {
  const listFn = api.hubListProposals;
  if (typeof listFn !== 'function') return EMPTY_PROPOSAL_PAGE;
  const result = await listFn(state, limit, cursor);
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

/** Paginated pending Memory Hub proposals, polled while the memory panel is open. */
export function useHubProposalsQuery(isOpen: boolean) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: hubProposalKeys.list('pending'),
    enabled: isOpen,
    initialPageParam: null as string | null,
    refetchInterval: isOpen ? 5000 : false,
    retry: false,
    queryFn: ({ pageParam }) =>
      fetchHubProposalsPage(api, 'pending', DEFAULT_HUB_PROPOSALS_PAGE_SIZE, pageParam),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
  });
}

/**
 * Executes proposal Accept / Reject calls independently per proposal ID so
 * concurrent clicks on different proposals never clobber each other's pending
 * state, cache invalidation, or inline error message.
 *
 * (A single `useMutation` observer only delivers per-call callbacks for the
 * latest invocation in TanStack Query.)
 */
export function useHubProposalDecisions() {
  const api = useApi();
  const queryClient = useQueryClient();
  const inFlightRef = useRef<Set<string>>(new Set());
  const [pendingById, setPendingById] = useState<Readonly<Record<string, HubProposalAction>>>({});
  const [errorById, setErrorById] = useState<Readonly<Record<string, string>>>({});

  const runDecision = useCallback(
    async (proposalId: string, action: HubProposalAction) => {
      if (inFlightRef.current.has(proposalId)) return;
      inFlightRef.current.add(proposalId);

      setErrorById((prev) => {
        if (!(proposalId in prev)) return prev;
        const next = { ...prev };
        delete next[proposalId];
        return next;
      });
      setPendingById((prev) => ({ ...prev, [proposalId]: action }));

      try {
        if (action === 'accept') {
          await acceptHubProposal(proposalId, api);
          await Promise.all([
            queryClient.invalidateQueries({ queryKey: hubProposalKeys.all }),
            queryClient.invalidateQueries({ queryKey: ['memory'] }),
            queryClient.invalidateQueries({ queryKey: ['conversationMemory'] }),
            queryClient.invalidateQueries({ queryKey: ['conversationKnowledge'] }),
          ]);
        } else {
          await rejectHubProposal(proposalId, api);
          await queryClient.invalidateQueries({ queryKey: hubProposalKeys.all });
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        setErrorById((prev) => ({ ...prev, [proposalId]: message }));
      } finally {
        inFlightRef.current.delete(proposalId);
        setPendingById((prev) => {
          if (!(proposalId in prev)) return prev;
          const next = { ...prev };
          delete next[proposalId];
          return next;
        });
      }
    },
    [api, queryClient],
  );

  const accept = useCallback(
    (proposalId: string) => {
      void runDecision(proposalId, 'accept');
    },
    [runDecision],
  );

  const reject = useCallback(
    (proposalId: string) => {
      void runDecision(proposalId, 'reject');
    },
    [runDecision],
  );

  return { pendingById, errorById, accept, reject };
}
