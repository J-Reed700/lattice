import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { HubProposalQueueSection } from '@/features/chat/components/HubProposalQueueSection';
import type { HubProposalDto } from '@/lib/bindings';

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
    state: 'pending',
    originInstance: null,
    createdAt: '2026-12-20T12:00:00Z',
    decidedAt: null,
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
    hubListProposals.mockResolvedValue({ ok: true, data: [] });
    renderQueue();

    await waitFor(() => expect(hubListProposals).toHaveBeenCalledWith('pending', null));
    expect(screen.queryByTestId('hub-proposal-queue')).not.toBeInTheDocument();
  });

  it('renders remember and revise proposals with scope, kind, provenance, and untrusted warning', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: [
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
        }),
        makeProposal({
          id: 'prop-forget',
          proposalKind: 'revise',
          reviseAction: 'forget',
          targetMemoryId: 'mem-42',
          statement: null,
          reason: 'Outdated deployment target',
          kind: null,
          scope: null,
          evidenceRefs: [],
          evidenceTrust: 'client',
        }),
      ],
    });
    renderQueue();

    const queue = await screen.findByTestId('hub-proposal-queue');
    expect(within(queue).getByTestId('hub-proposal-count')).toHaveTextContent('2');

    const items = within(queue).getAllByTestId('hub-proposal-item');
    expect(items).toHaveLength(2);

    const first = items[0];
    expect(first).toHaveTextContent('Remember');
    expect(first).toHaveTextContent('Engineering');
    expect(first).toHaveTextContent('constraint');
    expect(first).toHaveTextContent('Never skip integration tests before tagging a release.');
    expect(first).toHaveTextContent('From Builder · via mac-laptop');
    expect(within(first).getByTestId('hub-proposal-trust-untrusted')).toHaveTextContent('Untrusted');
    expect(within(first).getByTestId('hub-proposal-untrusted-warning')).toBeInTheDocument();
    expect(first).toHaveTextContent('2 evidence sources');
    expect(first).toHaveTextContent('doc:runbook-1');

    const second = items[1];
    expect(second).toHaveTextContent('Forget');
    expect(second).toHaveTextContent('Forget saved memory');
    expect(second).toHaveTextContent('mem-42');
    expect(second).toHaveTextContent('Reason: Outdated deployment target');
    expect(second).toHaveTextContent('Client source');
    expect(within(second).queryByTestId('hub-proposal-trust-untrusted')).not.toBeInTheDocument();
  });

  it('accepts a proposal with per-item pending state and invalidates proposal and memory queries', async () => {
    let resolveAccept!: (value: unknown) => void;
    hubAcceptProposal.mockImplementation(
      () => new Promise((resolve) => { resolveAccept = resolve; }),
    );
    hubListProposals.mockResolvedValue({
      ok: true,
      data: [
        makeProposal({ id: 'prop-a', statement: 'Fact A' }),
        makeProposal({ id: 'prop-b', statement: 'Fact B' }),
      ],
    });

    const { invalidateSpy } = renderQueue();
    const user = userEvent.setup();

    await screen.findByText('Fact A');
    const acceptA = screen.getByRole('button', { name: 'Accept proposal: Fact A' });
    const rejectA = screen.getByRole('button', { name: 'Reject proposal: Fact A' });
    const acceptB = screen.getByRole('button', { name: 'Accept proposal: Fact B' });

    await user.click(acceptA);

    expect(hubAcceptProposal).toHaveBeenCalledWith('prop-a');
    expect(acceptA).toBeDisabled();
    expect(rejectA).toBeDisabled();
    expect(acceptA).toHaveTextContent('Accepting…');
    expect(acceptB).toBeEnabled();

    resolveAccept({
      ok: true,
      data: {
        proposalId: 'prop-a',
        state: 'accepted',
        alreadyDecided: false,
        memoryId: 'mem-new',
      },
    });

    await waitFor(() => {
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['hubProposals'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['conversationMemory'] });
      expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ['conversationKnowledge'] });
    });
  });

  it('rejects a proposal and invalidates the proposal queue without invalidating memory', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: [makeProposal({ id: 'prop-r', statement: 'Discard me' })],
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
    });
    expect(invalidateSpy).not.toHaveBeenCalledWith({ queryKey: ['conversationMemory'] });
  });

  it('shows inline error feedback on the proposal when accepting fails and allows retry', async () => {
    hubListProposals.mockResolvedValue({
      ok: true,
      data: [makeProposal({ id: 'prop-err', statement: 'Retry me' })],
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

    hubListProposals.mockResolvedValueOnce({ ok: true, data: [] });
    await userEvent.click(screen.getByRole('button', { name: 'Try again' }));

    await waitFor(() => {
      expect(screen.queryByTestId('hub-proposal-queue')).not.toBeInTheDocument();
    });
  });
});
