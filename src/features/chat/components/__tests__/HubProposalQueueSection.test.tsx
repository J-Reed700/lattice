import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { HubProposalQueueSection } from '@/features/chat/components/HubProposalQueueSection';
import { DEFAULT_HUB_PROPOSALS_PAGE_SIZE } from '@/features/chat/hooks/useHubProposals';
import type { HubProposalDto, HubProposalPageDto } from '@/lib/bindings';

const hubListProposals = vi.hoisted(() => vi.fn());
const hubAcceptProposal = vi.hoisted(() => vi.fn());
const hubRejectProposal = vi.hoisted(() => vi.fn());

vi.mock('@/lib/api', () => {
  const mockApi = {
    hubListProposals,
    hubAcceptProposal,
    hubRejectProposal,
  };
  return { VaultAPI: mockApi, default: mockApi };
});

function makeProposal(overrides: Partial<HubProposalDto> = {}): HubProposalDto {
  return {
    id: 'prop-1',
    clientId: 'client-claude',
    clientName: 'Claude Code',
    operationId: 'op-1',
    proposalKind: 'remember',
    reviseAction: null,
    targetMemoryId: null,
    targetMemoryStatement: null,
    statement: 'Prefers concise Rust examples without boilerplate.',
    reason: null,
    kind: 'preference',
    scope: 'personal',
    vaultId: null,
    vaultName: null,
    validFrom: null,
    validUntil: null,
    evidenceRefs: ['doc:notes-1'],
    evidenceTrust: 'owner',
    provenanceTrust: 'owner',
    state: 'pending',
    originInstance: null,
    createdAt: '2026-12-20T12:00:00Z',
    decidedAt: null,
    ...overrides,
  };
}

function makePage(
  items: HubProposalDto[],
  overrides: Partial<Omit<HubProposalPageDto, 'items'>> = {},
): HubProposalPageDto {
  return {
    items,
    nextCursor: null,
    totalPending: items.length,
    ...overrides,
  };
}

function renderQueue(options: { isOpen?: boolean } = {}) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const invalidateSpy = vi.spyOn(queryClient, 'invalidateQueries');
  const view = render(
    <QueryClientProvider client={queryClient}>
      <HubProposalQueueSection isOpen={options.isOpen ?? true} />
    </QueryClientProvider>,
  );
  return { ...view, queryClient, invalidateSpy };
}

describe('HubProposalQueueSection', () => {
  beforeEach(() => {
    hubListProposals.mockReset();
    hubAcceptProposal.mockReset();
    hubRejectProposal.mockReset();
  });

  it('renders nothing when there are zero pending proposals', async () => {
    hubListProposals.mockResolvedValue({ ok: true, data: makePage([]) });
    renderQueue();

    await waitFor(() =>
      expect(hubListProposals).toHaveBeenCalledWith(
        'pending',
        DEFAULT_HUB_PROPOSALS_PAGE_SIZE,
        null,
      ),
    );
    expect(screen.queryByTestId('hub-proposal-queue')).not.toBeInTheDocument();
  });

  it('renders totalPending badge and loads additional pages with Load more', async () => {
    hubListProposals
      .mockResolvedValueOnce({
        ok: true,
        data: makePage([makeProposal({ id: 'prop-1', statement: 'First page fact' })], {
          nextCursor: 'cursor-page-2',
          totalPending: 120,
        }),
      })
      .mockResolvedValueOnce({
        ok: true,
        data: makePage(
          [
            makeProposal({ id: 'prop-1', statement: 'First page fact' }),
            makeProposal({ id: 'prop-2', statement: 'Second page fact' }),
          ],
          {
            nextCursor: null,
            totalPending: 120,
          },
        ),
      });

    renderQueue();
    const user = userEvent.setup();

    const queue = await screen.findByTestId('hub-proposal-queue');
    expect(within(queue).getByTestId('hub-proposal-count')).toHaveTextContent('120');
    expect(within(queue).getAllByTestId('hub-proposal-item')).toHaveLength(1);

    const loadMore = screen.getByRole('button', { name: 'Load more' });
    await user.click(loadMore);

    await waitFor(() => {
      expect(hubListProposals).toHaveBeenLastCalledWith(
        'pending',
        DEFAULT_HUB_PROPOSALS_PAGE_SIZE,
        'cursor-page-2',
      );
    });
    expect(await screen.findByText('Second page fact')).toBeInTheDocument();
    // Duplicate item from overlapping cursor window is deduplicated.
    expect(within(queue).getAllByTestId('hub-proposal-item')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: 'Load more' })).not.toBeInTheDocument();
  });

  it('renders remember and revise proposals with target statement, provenance, and untrusted evidence warning', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([
        makeProposal({
          id: 'prop-remember',
          scope: 'space',
          vaultId: 'space-eng',
          vaultName: 'Engineering',
          kind: 'constraint',
          statement: 'Never skip integration tests before tagging a release.',
          clientName: 'Builder',
          originInstance: 'mac-laptop',
          evidenceRefs: ['doc:runbook-1', 'passage:runbook-1#p4'],
          evidenceTrust: 'untrusted',
          provenanceTrust: 'client',
        }),
        makeProposal({
          id: 'prop-forget',
          proposalKind: 'revise',
          reviseAction: 'forget',
          targetMemoryId: 'mem-42',
          targetMemoryStatement: 'Deploy exclusively to us-west-1.',
          statement: null,
          reason: 'Outdated deployment target',
          kind: null,
          scope: null,
          evidenceRefs: ['doc:deploy-2'],
          evidenceTrust: 'client',
          provenanceTrust: 'client',
        }),
        makeProposal({
          id: 'prop-correct',
          proposalKind: 'revise',
          reviseAction: 'correct',
          targetMemoryId: 'mem-99',
          targetMemoryStatement: 'Staging uses Postgres 14.',
          statement: 'Staging uses Postgres 16.',
          kind: null,
          scope: null,
          evidenceRefs: ['doc:infra-3'],
          evidenceTrust: 'owner',
          provenanceTrust: 'owner',
        }),
        makeProposal({
          id: 'prop-fallback-uuid',
          proposalKind: 'revise',
          reviseAction: 'verify',
          targetMemoryId: 'mem-missing-label',
          targetMemoryStatement: null,
          statement: null,
          kind: null,
          scope: null,
          evidenceRefs: ['doc:audit-1'],
          evidenceTrust: 'client',
          provenanceTrust: 'client',
        }),
      ]),
    });
    renderQueue();

    const queue = await screen.findByTestId('hub-proposal-queue');
    expect(within(queue).getByTestId('hub-proposal-count')).toHaveTextContent('4');

    const items = within(queue).getAllByTestId('hub-proposal-item');
    expect(items).toHaveLength(4);

    const rememberCard = items[0];
    expect(rememberCard).toHaveTextContent('Remember');
    expect(rememberCard).toHaveTextContent('Engineering');
    expect(rememberCard).toHaveTextContent('constraint');
    expect(rememberCard).toHaveTextContent('Never skip integration tests before tagging a release.');
    expect(rememberCard).toHaveTextContent('From Builder · via mac-laptop');
    expect(within(rememberCard).getByTestId('hub-proposal-trust-untrusted')).toHaveTextContent(
      'Untrusted source',
    );
    expect(within(rememberCard).getByTestId('hub-proposal-untrusted-warning')).toBeInTheDocument();
    expect(rememberCard).toHaveTextContent('2 evidence sources');
    expect(rememberCard).toHaveTextContent('doc:runbook-1');

    const forgetCard = items[1];
    expect(forgetCard).toHaveTextContent('Forget');
    expect(within(forgetCard).getByTestId('hub-proposal-summary')).toHaveTextContent(
      'Deploy exclusively to us-west-1.',
    );
    expect(forgetCard).not.toHaveTextContent('mem-42');
    expect(forgetCard).toHaveTextContent('Reason: Outdated deployment target');
    expect(forgetCard).toHaveTextContent('Client source');
    expect(within(forgetCard).queryByTestId('hub-proposal-trust-untrusted')).not.toBeInTheDocument();

    const correctCard = items[2];
    expect(correctCard).toHaveTextContent('Correct');
    expect(within(correctCard).getByTestId('hub-proposal-summary')).toHaveTextContent(
      'Staging uses Postgres 16.',
    );
    expect(within(correctCard).getByTestId('hub-proposal-target-statement')).toHaveTextContent(
      'Replaces: Staging uses Postgres 14.',
    );
    expect(correctCard).not.toHaveTextContent('mem-99');

    const fallbackCard = items[3];
    expect(fallbackCard).toHaveTextContent('Verify');
    expect(within(fallbackCard).getByTestId('hub-proposal-summary')).toHaveTextContent(
      'Verify saved memory',
    );
    expect(fallbackCard).toHaveTextContent('mem-missing-label');
  });

  it('shows a neutral review badge for no-evidence proposals instead of the untrusted warning', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([
        makeProposal({
          id: 'prop-owner-forwarded',
          statement: 'Prefer morning deep-work blocks.',
          clientName: 'Mac Desktop',
          evidenceRefs: [],
          evidenceTrust: 'untrusted',
          provenanceTrust: 'owner',
        }),
        makeProposal({
          id: 'prop-client-no-evidence',
          statement: 'Uses pnpm for frontend packages.',
          clientName: 'Claude Code',
          evidenceRefs: [],
          evidenceTrust: 'untrusted',
          provenanceTrust: 'client',
        }),
      ]),
    });
    renderQueue();

    const items = await screen.findAllByTestId('hub-proposal-item');
    expect(items).toHaveLength(2);

    const ownerForwarded = items[0];
    expect(within(ownerForwarded).getByTestId('hub-proposal-trust-review')).toHaveTextContent(
      'From your device',
    );
    expect(within(ownerForwarded).getByTestId('hub-proposal-review-note')).toHaveTextContent(
      'From your device · review before accepting.',
    );
    expect(
      within(ownerForwarded).queryByTestId('hub-proposal-trust-untrusted'),
    ).not.toBeInTheDocument();
    expect(
      within(ownerForwarded).queryByTestId('hub-proposal-untrusted-warning'),
    ).not.toBeInTheDocument();

    const clientNoEvidence = items[1];
    expect(within(clientNoEvidence).getByTestId('hub-proposal-trust-review')).toHaveTextContent(
      'No evidence attached',
    );
    expect(within(clientNoEvidence).getByTestId('hub-proposal-review-note')).toHaveTextContent(
      'No evidence attached · review before accepting.',
    );
    expect(
      within(clientNoEvidence).queryByTestId('hub-proposal-trust-untrusted'),
    ).not.toBeInTheDocument();
    expect(
      within(clientNoEvidence).queryByTestId('hub-proposal-untrusted-warning'),
    ).not.toBeInTheDocument();
  });

  it('handles concurrent Accept clicks independently when one fails and the other succeeds', async () => {
    let resolveA!: (value: unknown) => void;
    let resolveB!: (value: unknown) => void;
    hubAcceptProposal.mockImplementation((proposalId: string) => {
      if (proposalId === 'prop-a') {
        return new Promise((resolve) => {
          resolveA = resolve;
        });
      }
      return new Promise((resolve) => {
        resolveB = resolve;
      });
    });
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([
        makeProposal({ id: 'prop-a', statement: 'Fact A' }),
        makeProposal({ id: 'prop-b', statement: 'Fact B' }),
      ]),
    });

    const { invalidateSpy } = renderQueue();
    const user = userEvent.setup();

    await screen.findByText('Fact A');
    const acceptA = screen.getByRole('button', { name: 'Accept proposal: Fact A' });
    const rejectA = screen.getByRole('button', { name: 'Reject proposal: Fact A' });
    const acceptB = screen.getByRole('button', { name: 'Accept proposal: Fact B' });
    const rejectB = screen.getByRole('button', { name: 'Reject proposal: Fact B' });

    await user.click(acceptA);
    expect(acceptA).toBeDisabled();
    expect(rejectA).toBeDisabled();
    expect(acceptA).toHaveTextContent('Accepting…');
    expect(acceptB).toBeEnabled();

    await user.click(acceptB);
    expect(acceptB).toBeDisabled();
    expect(rejectB).toBeDisabled();
    expect(acceptB).toHaveTextContent('Accepting…');
    expect(acceptA).toBeDisabled();
    expect(hubAcceptProposal).toHaveBeenCalledTimes(2);

    resolveA({ ok: false, error: 'conflict on A' });
    resolveB({
      ok: true,
      data: {
        proposalId: 'prop-b',
        state: 'accepted',
        alreadyDecided: false,
        memoryId: 'mem-b',
      },
    });

    await waitFor(() => {
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hubProposals'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['conversationMemory'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['conversationKnowledge'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['memory'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hub', 'vaults'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hub', 'memoryAccess'] });
    });

    const items = screen.getAllByTestId('hub-proposal-item');
    const errorA = await within(items[0]).findByTestId('hub-proposal-item-error');
    expect(errorA).toHaveAttribute('role', 'alert');
    expect(errorA).toHaveTextContent('conflict on A');
    expect(within(items[1]).queryByTestId('hub-proposal-item-error')).not.toBeInTheDocument();

    await waitFor(() => {
      expect(acceptA).toBeEnabled();
      expect(acceptB).toBeEnabled();
    });
  });

  it('rejects a proposal and refreshes the queue and every memory view', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([makeProposal({ id: 'prop-r', statement: 'Discard me' })]),
    });
    hubRejectProposal.mockResolvedValue({
      ok: true,
      data: {
        proposalId: 'prop-r',
        state: 'rejected',
        alreadyDecided: false,
        memoryId: null,
      },
    });

    const { invalidateSpy } = renderQueue();
    const user = userEvent.setup();

    const rejectButton = await screen.findByRole('button', { name: 'Reject proposal: Discard me' });
    await user.click(rejectButton);

    await waitFor(() => {
      expect(hubRejectProposal).toHaveBeenCalledWith('prop-r');
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hubProposals'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['memory'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hub', 'vaults'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hub', 'memoryAccess'] });
    });
  });

  it('shows a proposal’s dates as the reader’s own days', async () => {
    const validFrom = new Date(2026, 9, 20).toISOString();
    const validUntil = new Date(2026, 9, 22, 23, 59, 59, 999).toISOString();
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([makeProposal({ validFrom, validUntil })]),
    });
    renderQueue();

    expect(await screen.findByText('From 2026-10-20 · Until 2026-10-22')).toBeInTheDocument();
  });

  it('shows inline error feedback on the proposal when accepting fails and allows retry', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: makePage([makeProposal({ id: 'prop-err', statement: 'Retry me' })]),
    });
    hubAcceptProposal.mockResolvedValueOnce({
      ok: false,
      error: 'database busy',
    });

    renderQueue();
    const user = userEvent.setup();

    const acceptButton = await screen.findByRole('button', { name: 'Accept proposal: Retry me' });
    await user.click(acceptButton);

    const alert = await screen.findByTestId('hub-proposal-item-error');
    expect(alert).toHaveAttribute('role', 'alert');
    expect(alert).toHaveTextContent('database busy');
    expect(acceptButton).toBeEnabled();
  });

  it('gracefully renders nothing when hubListProposals is absent from the API client', async () => {
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <ApiProvider client={{} as never}>
        <QueryClientProvider client={queryClient}>
          <HubProposalQueueSection isOpen />
        </QueryClientProvider>
      </ApiProvider>,
    );

    await waitFor(() => {
      expect(screen.queryByTestId('hub-proposal-queue')).not.toBeInTheDocument();
    });
  });

  it('shows an error alert with retry when loading proposals fails', async () => {
    hubListProposals.mockResolvedValueOnce({
      ok: false,
      error: 'proposal store offline',
    });

    renderQueue();

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent("Couldn't load proposals");
    expect(alert).toHaveTextContent('proposal store offline');

    hubListProposals.mockResolvedValueOnce({ ok: true, data: makePage([]) });
    await userEvent.click(screen.getByRole('button', { name: 'Try again' }));

    await waitFor(() => {
      expect(screen.queryByTestId('hub-proposal-queue')).not.toBeInTheDocument();
    });
  });
});
