import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { MemoryCatalogRequestDto } from '@/lib/bindings';
import { HUB_PROPOSALS_REFETCH_MS } from '@/shared/memory/proposalPolling';

import { catalogOf, memory, ok, refuse, renderWorkspace, rowLabels } from './support';

const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), warning: vi.fn(), info: vi.fn() }));
vi.mock('@/stores/toastStore', () => ({ toast }));
// jsdom has no layout, so the list would see a viewport of no height.
vi.mock('@tanstack/react-virtual', () => ({
  useVirtualizer: ({ count, getItemKey }: { count: number; getItemKey: (index: number) => React.Key }) => ({
    getTotalSize: () => count * 90,
    getVirtualItems: () =>
      Array.from({ length: count }, (_value, index) => ({ index, key: getItemKey(index), start: index * 90 })),
    measureElement: () => {},
  }),
}));

beforeEach(() => {
  Object.values(toast).forEach((fn) => fn.mockClear());
});

describe('MemoryWorkspace', () => {
  it('lists catalog items, opens inspector with Rust Policy external access, and creates a manual memory', async () => {
    const sampleItem = {
      id: 'mem_1',
      conversationId: 'manual_memory:space_general',
      conversationTitle: 'Saved Memories',
      isSystemLedger: true,
      label: 'Prefer strict Rust clippy lints',
      kind: 'preference',
      state: 'active',
      scope: 'personal',
      spaceId: null,
      spaceName: null,
      spaceSensitivity: 'personal',
      origin: 'manual',
      learnedAt: '2026-12-20T10:00:00Z',
      validFrom: null,
      validUntil: null,
      verifiedAt: '2026-12-20T10:00:00Z',
      forgotten: false,
      supersededBy: null,
      evidence: [
        {
          messageId: 'msg_1',
          sequence: 1,
          role: 'user',
          purpose: 'assertion',
          startByte: 0,
          endByte: 31,
          text: 'Prefer strict Rust clippy lints',
        },
      ],
    };

    const { api } = renderWorkspace({
      memoryGetSummaryCounts: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          active: 1,
          personal: 1,
          needsVerification: 0,
          expiringSoon: 0,
          archived: 0,
          bySpace: [
            { spaceId: 'space_general', spaceName: 'General', sensitivity: 'personal', activeCount: 1 },
          ],
        },
      }),
      memoryListCatalog: vi.fn().mockResolvedValue({
        ok: true,
        data: { items: [sampleItem], nextCursor: null },
      }),
      memoryGetDetail: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          item: sampleItem,
          revisions: [
            {
              id: 'mem_1',
              label: sampleItem.label,
              state: 'active',
              learnedAt: sampleItem.learnedAt,
              supersededBy: null,
            },
          ],
        },
      }),
      hubPreviewMemoryAccess: vi.fn().mockResolvedValue({
        ok: true,
        data: [
          { clientId: 'c1', clientName: 'Claude Code', canRead: true, canSync: false, blockReason: null },
          { clientId: 'c2', clientName: 'Spoke', canRead: false, canSync: false, blockReason: 'no_read_access' },
        ],
      }),
    });

    // Item renders in main stream
    expect(await screen.findByText('Prefer strict Rust clippy lints')).toBeInTheDocument();

    // Clicking opens inspector drawer showing Rust Policy access verdicts
    fireEvent.click(screen.getByText('Prefer strict Rust clippy lints'));
    expect(await screen.findByText('Claude Code')).toBeInTheDocument();
    expect(screen.getByText('Can recall')).toBeInTheDocument();
    expect(screen.getByText('Write-only client')).toBeInTheDocument();

    // Open "+ Remember" composer and submit a manual memory
    fireEvent.click(screen.getByRole('button', { name: /Remember/i }));
    const textarea = await screen.findByLabelText('Statement');
    fireEvent.change(textarea, { target: { value: 'Always serialize Cargo builds' } });
    fireEvent.click(screen.getByRole('button', { name: /^Remember$/i }));

    await waitFor(() => {
      expect(api.memoryCreate).toHaveBeenCalledWith(
        expect.objectContaining({
          text: 'Always serialize Cargo builds',
          kind: 'user_fact',
          scope: 'personal',
        }),
      );
    });
  });

  it('shows pending proposals banner and diff view in Proposals inbox', async () => {
    const { api } = renderWorkspace({
      hubPendingProposalCount: vi.fn().mockResolvedValue({ ok: true, data: 1 }),
      hubListProposals: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          items: [
            {
              id: 'prop_1',
              clientId: 'c1',
              clientName: 'Claude Code',
              operationId: 'op_1',
              proposalKind: 'revise',
              reviseAction: 'correct',
              targetMemoryId: 'mem_1',
              targetMemoryStatement: 'Uses PostgreSQL 15',
              statement: 'Uses PostgreSQL 16',
              reason: 'Upgraded in Q4',
              kind: 'user_fact',
              scope: 'personal',
              vaultId: null,
              vaultName: null,
              validFrom: null,
              validUntil: null,
              evidenceRefs: [],
              evidenceTrust: 'untrusted',
              provenanceTrust: 'client',
              state: 'pending',
              originInstance: null,
              createdAt: '2026-12-20T12:00:00Z',
              decidedAt: null,
            },
          ],
          nextCursor: null,
          totalPending: 1,
        },
      }),
    });

    // Pending banner appears on All active view
    const reviewBtn = await screen.findByRole('button', { name: /Review inbox/i });
    fireEvent.click(reviewBtn);

    // Current -> Proposed diff and Untrusted warning both render
    expect(await screen.findByText('Uses PostgreSQL 15')).toBeInTheDocument();
    expect(screen.getByText('Uses PostgreSQL 16')).toBeInTheDocument();
    expect(screen.getByText('Untrusted source')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /^Accept$/i }));
    await waitFor(() => {
      expect(api.hubAcceptProposal).toHaveBeenCalledWith('prop_1');
    });
  });

  it('says who can read each memory in plain words', async () => {
    renderWorkspace({
      memoryListCatalog: catalogOf([
        memory({ id: 'm1', label: 'One', scope: 'personal' }),
        memory({ id: 'm2', label: 'Two', scope: 'space', spaceId: 'sp', spaceName: 'Health', spaceSensitivity: 'restricted' }),
        memory({ id: 'm3', label: 'Three', scope: 'folder' }),
        memory({ id: 'm4', label: 'Four', scope: 'course' }),
        memory({ id: 'm5', label: 'Five', scope: 'conversation' }),
      ]),
    });
    await screen.findByText('One');
    expect(rowLabels()).toEqual([
      expect.stringContaining('Personal'),
      expect.stringMatching(/Health.*Restricted/),
      expect.stringContaining('Folder chats'),
      expect.stringContaining('Course chats'),
      expect.stringContaining('Private'),
    ]);
  });

  it('loads every page as the end of the list is drawn, and offers a retry when one fails', async () => {
    const items = Array.from({ length: 5 }, (_value, index) => memory({ id: `m${index}`, label: `Fact ${index}` }));
    const catalog = catalogOf(items, 2);
    let failed = false;
    const memoryListCatalog = vi.fn(async (request: MemoryCatalogRequestDto) => {
      if (request.cursor === '4' && !failed) {
        failed = true;
        return { ok: false as const, error: 'database is locked' };
      }
      return catalog(request);
    });
    renderWorkspace({ memoryListCatalog: memoryListCatalog as never });

    expect(await screen.findByText(/Could not load more memories: database is locked/)).toBeInTheDocument();
    expect(rowLabels()).toHaveLength(4);
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText('Fact 4')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('forgets only the ticked memories the search still shows', async () => {
    const { api } = renderWorkspace({
      memoryListCatalog: catalogOf([memory({ id: 'tea', label: 'Likes tea' }), memory({ id: 'cats', label: 'Has two cats' })]),
      memoryBulkCommand: ok({ updatedCount: 1, skippedIds: [] }),
    });
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Select memory Likes tea' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select memory Has two cats' }));
    expect(screen.getByText('2 selected')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Search memories'), { target: { value: 'tea' } });
    expect(await screen.findByText('1 selected')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Forget' }));

    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('Forgot 1 memory', undefined));
    expect(api.memoryBulkCommand).toHaveBeenCalledWith({
      action: 'forget', memoryIds: ['tea'], scope: null, spaceId: null,
    });
    expect(screen.queryByText('1 selected')).not.toBeInTheDocument();
  });

  it('does not resurrect hidden selections when a search filter is cleared', async () => {
    renderWorkspace({
      memoryListCatalog: catalogOf([memory({ id: 'tea', label: 'Likes tea' }), memory({ id: 'cats', label: 'Has two cats' })]),
    });
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Select memory Likes tea' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select memory Has two cats' }));
    expect(screen.getByText('2 selected')).toBeInTheDocument();

    const search = screen.getByLabelText('Search memories');
    fireEvent.change(search, { target: { value: 'tea' } });
    expect(await screen.findByText('1 selected')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('checkbox', { name: 'Select memory Likes tea' }));
    expect(screen.queryByText('1 selected')).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: '' } });
    expect(await screen.findByText('Has two cats')).toBeInTheDocument();
    expect(screen.queryByText(/selected/)).not.toBeInTheDocument();
  });

  it('searches once typing pauses, not on every key', async () => {
    const memoryListCatalog = catalogOf([memory({ id: 'tea', label: 'Likes tea' })]);
    renderWorkspace({ memoryListCatalog });
    await screen.findByText('Likes tea');
    const search = screen.getByLabelText('Search memories');
    ['c', 'co', 'cof', 'coffee'].forEach((value) => fireEvent.change(search, { target: { value } }));

    expect(await screen.findByText('No memories match')).toBeInTheDocument();
    expect(memoryListCatalog.mock.calls.map(([request]) => request.text)).toEqual([null, 'coffee']);
  });

  it('reports memories a bulk action could not change, and refreshes even when it fails', async () => {
    const memoryListCatalog = catalogOf([memory({ id: 'a', label: 'First' }), memory({ id: 'b', label: 'Second' })]);
    const memoryBulkCommand = vi.fn()
      .mockResolvedValueOnce({ ok: true, data: { updatedCount: 1, skippedIds: ['b'] } })
      .mockResolvedValueOnce({ ok: true, data: { updatedCount: 0, skippedIds: ['a'] } })
      .mockResolvedValueOnce({ ok: false, error: 'disk full' });
    renderWorkspace({ memoryListCatalog, memoryBulkCommand });
    const run = async (labels: string[]) => {
      for (const label of labels) {
        fireEvent.click(await screen.findByRole('checkbox', { name: `Select memory ${label}` }));
      }
      const bar = screen.getByText(`${labels.length} selected`).parentElement as HTMLElement;
      fireEvent.click(within(bar).getByRole('button', { name: 'Check' }));
    };

    await run(['First', 'Second']);
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith(
      'Checked 1 memory', { message: expect.stringContaining('1 memory could not be changed') },
    ));
    await run(['First']);
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith('No memories were changed', expect.anything()));
    const reads = memoryListCatalog.mock.calls.length;
    await run(['First']);
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith('Bulk action failed', { message: 'disk full' }));
    expect(memoryListCatalog.mock.calls.length).toBeGreaterThan(reads);
  });

  it('says how far a bulk action got before it failed, and keeps the rest ticked', async () => {
    const items = [memory({ id: 'a', label: 'First' }), memory({ id: 'b', label: 'Second' })];
    const memoryBulkCommand = vi.fn().mockImplementation(async () => {
      items.splice(0, 1);
      return { ok: true, data: { updatedCount: 1, skippedIds: [], failure: 'database is locked' } };
    });
    renderWorkspace({ memoryListCatalog: catalogOf(items), memoryBulkCommand });
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Select memory First' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select memory Second' }));
    const bar = screen.getByText('2 selected').parentElement as HTMLElement;
    fireEvent.click(within(bar).getByRole('button', { name: 'Forget' }));

    await waitFor(() => expect(toast.error).toHaveBeenCalledWith(
      'Forgot 1 memory; the rest were not changed', { message: 'database is locked' },
    ));
    expect(toast.success).not.toHaveBeenCalled();
    expect(await screen.findByText('1 selected')).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: 'Select memory Second' })).toBeChecked();
  });

  it('notices proposals that arrive while the page is open', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const hubPendingProposalCount = ok(0);
      renderWorkspace({ hubPendingProposalCount });
      await screen.findByText('No memories here yet');
      expect(screen.queryByRole('button', { name: 'Review inbox' })).not.toBeInTheDocument();

      hubPendingProposalCount.mockResolvedValue({ ok: true, data: 2 });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(HUB_PROPOSALS_REFETCH_MS);
      });
      expect(await screen.findByRole('button', { name: 'Review inbox' })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps what is being typed when the counts refresh behind the editor', async () => {
    const memoryGetSummaryCounts = ok({
      active: 0, personal: 0, needsVerification: 0, expiringSoon: 0, archived: 0,
      bySpace: [{ spaceId: 'sp', spaceName: 'Work', sensitivity: 'personal', activeCount: 0 }],
    });
    const { queryClient } = renderWorkspace({ memoryGetSummaryCounts });
    await screen.findByText('No memories here yet');
    fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
    fireEvent.change(await screen.findByLabelText('Statement'), { target: { value: 'Half a thought' } });

    memoryGetSummaryCounts.mockResolvedValue({
      ok: true,
      data: {
        active: 3, personal: 3, needsVerification: 0, expiringSoon: 0, archived: 0,
        bySpace: [{ spaceId: 'sp', spaceName: 'Work', sensitivity: 'personal', activeCount: 3 }],
      },
    });
    await queryClient.invalidateQueries({ queryKey: ['memory'] });
    await waitFor(() => expect(memoryGetSummaryCounts.mock.calls.length).toBeGreaterThan(1));
    expect(screen.getByLabelText('Statement')).toHaveValue('Half a thought');
  });

  it('corrects the wording without moving the dates a memory already had', async () => {
    const item = memory({
      id: 'm1', label: 'On sabbatical', validFrom: '2026-12-01T08:30:00Z', validUntil: '2027-01-15T17:00:00Z',
    });
    const { api } = renderWorkspace({
      memoryListCatalog: catalogOf([item]),
      memoryGetDetail: ok({ item, revisions: [] }),
      memoryApplyCommand: ok({ itemId: 'm2' }),
    });
    fireEvent.click(await screen.findByText('On sabbatical'));
    fireEvent.click(await screen.findByRole('button', { name: 'Correct' }));
    const statement = await screen.findByLabelText('Statement');
    expect(statement).toHaveValue('On sabbatical');
    fireEvent.change(statement, { target: { value: 'On sabbatical in Lisbon' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save correction' }));

    await waitFor(() => expect(api.memoryApplyCommand).toHaveBeenCalledWith({
      action: 'correct', memoryId: 'm1', text: 'On sabbatical in Lisbon', scope: null, spaceId: null,
      validFrom: '2026-12-01T08:30:00Z', validUntil: '2027-01-15T17:00:00Z',
    }));
    await waitFor(() => expect(api.memoryGetDetail).toHaveBeenCalledWith('m2'));
  });

  it('keeps the editor open with its text when saving fails', async () => {
    renderWorkspace({ memoryCreate: refuse('Memory text is required') });
    await screen.findByText('No memories here yet');
    fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
    fireEvent.change(await screen.findByLabelText('Statement'), { target: { value: 'Keep me' } });
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Remember' }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith(
      'Could not save memory', { message: 'Memory text is required' },
    ));
    expect(screen.getByLabelText('Statement')).toHaveValue('Keep me');
  });

  it('never says a memory is unshared when the access check failed', async () => {
    const item = memory({ id: 'm1', label: 'Allergic to nuts' });
    renderWorkspace({
      memoryListCatalog: catalogOf([item]),
      memoryGetDetail: ok({ item, revisions: [] }),
      hubPreviewMemoryAccess: refuse('database is locked'),
    });
    fireEvent.click(await screen.findByText('Allergic to nuts'));
    expect(await screen.findByText('Could not check who can read this: database is locked')).toBeInTheDocument();
    expect(screen.queryByText(/No active external clients/)).not.toBeInTheDocument();
  });

  it('forgets from the details panel and restores from the archive', async () => {
    const active = memory({ id: 'm1', label: 'Plays chess' });
    const forgotten = memory({ id: 'm2', label: 'Plays go', forgotten: true });
    const memoryListCatalog = vi.fn(async (request: MemoryCatalogRequestDto) => ({
      ok: true as const,
      data: { items: request.lifecycle === 'archived' ? [forgotten] : [active], nextCursor: null },
    }));
    const { api } = renderWorkspace({
      memoryListCatalog: memoryListCatalog as never,
      memoryGetDetail: ok({ item: active, revisions: [] }),
      memoryApplyCommand: ok({ itemId: 'm1' }),
    });
    fireEvent.click(await screen.findByText('Plays chess'));
    fireEvent.click(await screen.findByRole('button', { name: 'Forget' }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('Memory forgotten'));

    fireEvent.click(screen.getByRole('button', { name: /Archived & forgotten/ }));
    await screen.findByText('Plays go');
    fireEvent.click(screen.getByRole('button', { name: 'Restore' }));
    await waitFor(() => expect(api.memoryApplyCommand).toHaveBeenLastCalledWith(
      expect.objectContaining({ action: 'restore', memoryId: 'm2' }),
    ));
  });

  it('accepts everything from the owner’s devices and says what it had to leave', async () => {
    const proposal = (id: string) => ({
      id, clientId: 'c1', clientName: 'Laptop', operationId: id, proposalKind: 'remember', reviseAction: null,
      targetMemoryId: null, targetMemoryStatement: null, statement: `Fact ${id}`, reason: null, kind: 'user_fact',
      scope: 'personal', vaultId: null, vaultName: null, validFrom: null, validUntil: null, evidenceRefs: [],
      evidenceTrust: 'owner', provenanceTrust: 'owner', state: 'pending', originInstance: null,
      createdAt: '2026-12-20T12:00:00Z', decidedAt: null,
    });
    renderWorkspace({
      hubPendingProposalCount: ok(3),
      hubListProposals: ok({ items: [proposal('p1'), proposal('p2')], nextCursor: 'more', totalPending: 3 }),
      hubAcceptOwnerProposals: ok({ acceptedCount: 2, skippedCount: 1 }),
    });
    fireEvent.click(await screen.findByRole('button', { name: 'Review inbox' }));
    expect(await screen.findByText(/includes any not loaded yet/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Accept all from my devices' }));
    await waitFor(() => expect(toast.warning).toHaveBeenCalledWith(
      'Accepted 2 proposals from your devices', { message: expect.stringContaining('1 proposal could not be accepted') },
    ));
  });
});
