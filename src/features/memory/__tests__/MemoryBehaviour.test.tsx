import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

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

const details = () => screen.getByRole('complementary', { name: 'Memory details' });
const queryDetails = () => screen.queryByRole('complementary', { name: 'Memory details' });
const openRow = (label: string) => screen.getByRole('button', { name: new RegExp(label) });

async function openComposer(statement: string) {
  fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
  fireEvent.change(await screen.findByLabelText('Statement'), { target: { value: statement } });
}

const submitComposer = () =>
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Remember' }));

const calendar = () => screen.getByRole('dialog', { name: 'Date picker calendar' });
const openCalendar = (field: 'Valid from' | 'Valid until') =>
  fireEvent.click(screen.getByRole('button', { name: field }));
const dayButton = (name: RegExp) => within(calendar()).getByRole('button', { name });
const pickDay = (field: 'Valid from' | 'Valid until', name: RegExp) => {
  openCalendar(field);
  fireEvent.click(dayButton(name));
};

describe('validity days in the composer', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 9, 20, 15, 30));
  });
  afterEach(() => vi.useRealTimers());

  const renderComposer = async () => {
    const utils = renderWorkspace();
    await screen.findByText('No memories here yet');
    await openComposer('Parking permit');
    return utils;
  };

  it('accepts a range that starts and ends on the same day', async () => {
    const { api } = await renderComposer();
    pickDay('Valid from', /October 22nd, 2026/);
    openCalendar('Valid until');
    expect(dayButton(/October 21st, 2026/)).toBeDisabled();
    fireEvent.click(dayButton(/October 22nd, 2026/));
    submitComposer();

    await waitFor(() => expect(api.memoryCreate).toHaveBeenCalledWith(expect.objectContaining({
      validFrom: new Date(2026, 9, 22).toISOString(),
      validUntil: new Date(2026, 9, 22, 23, 59, 59, 999).toISOString(),
    })));
  });

  it('keeps a memory valid until today in use until tonight', async () => {
    const { api } = await renderComposer();
    expect(screen.getByText('Used through the end of that day.')).toBeInTheDocument();
    openCalendar('Valid until');
    expect(dayButton(/October 19th, 2026/)).toBeDisabled();
    fireEvent.click(within(calendar()).getByRole('button', { name: 'Today' }));
    submitComposer();

    await waitFor(() => expect(api.memoryCreate).toHaveBeenCalledWith(expect.objectContaining({
      validFrom: null,
      validUntil: new Date(2026, 9, 20, 23, 59, 59, 999).toISOString(),
    })));
  });

  it('will not save a window that ends before it starts', async () => {
    const { api } = await renderComposer();
    pickDay('Valid until', /October 22nd, 2026/);
    pickDay('Valid from', /October 25th, 2026/);

    expect(screen.getByRole('alert')).toHaveTextContent('“Valid until” is before “Valid from”.');
    expect(within(screen.getByRole('dialog')).getByRole('button', { name: 'Remember' })).toBeDisabled();
    expect(api.memoryCreate).not.toHaveBeenCalled();
  });

  it('closes the calendar, not the editor, on Escape', async () => {
    await renderComposer();
    openCalendar('Valid from');
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' });

    expect(screen.queryByRole('dialog', { name: 'Date picker calendar' })).not.toBeInTheDocument();
    expect(screen.getByLabelText('Statement')).toHaveValue('Parking permit');
  });
});

describe('a save that finishes late', () => {
  it('leaves a newer editor open', async () => {
    let finish: (value: unknown) => void = () => {};
    const memoryCreate = vi.fn(() => new Promise((resolve) => { finish = resolve; }));
    renderWorkspace({ memoryCreate: memoryCreate as never });
    await screen.findByText('No memories here yet');
    await openComposer('First thought');
    submitComposer();
    await waitFor(() => expect(memoryCreate).toHaveBeenCalled());
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await openComposer('Second thought');

    await act(async () => finish({ ok: true, data: { itemId: 'm9' } }));

    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('Memory saved'));
    expect(screen.getByLabelText('Statement')).toHaveValue('Second thought');
  });
});

describe('closing the composer', () => {
  const statement = () => screen.queryByLabelText('Statement');
  // By text: under the question the editor is hidden from queries by role.
  const question = () => screen.queryByRole('dialog', { name: 'Discard what you typed?' });
  const pressEscape = () => fireEvent.keyDown(statement() as HTMLElement, { key: 'Escape' });
  const clickOutside = async () => {
    // Radix starts listening for outside clicks a tick after a dialog opens.
    await act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
    fireEvent.pointerDown(document.body);
  };
  const emptyWorkspace = async (overrides?: Parameters<typeof renderWorkspace>[0]) => {
    const utils = renderWorkspace(overrides);
    await screen.findByText('No memories here yet');
    return utils;
  };

  it('closes an untouched editor on Escape or a click outside', async () => {
    await emptyWorkspace();
    fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
    await screen.findByLabelText('Statement');
    pressEscape();
    expect(statement()).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Remember' }));
    await screen.findByLabelText('Statement');
    await clickOutside();
    expect(statement()).not.toBeInTheDocument();
    expect(question()).not.toBeInTheDocument();
  });

  it('keeps what was typed through a click outside, and asks on Escape or the X', async () => {
    await emptyWorkspace();
    await openComposer('Parking permit');
    await clickOutside();
    expect(statement()).toHaveValue('Parking permit');
    expect(question()).not.toBeInTheDocument();

    pressEscape();
    expect(question()).toBeInTheDocument();
    // Escape in the question answers only the question.
    fireEvent.keyDown(screen.getByRole('button', { name: 'Keep editing' }), { key: 'Escape' });
    expect(question()).not.toBeInTheDocument();
    expect(statement()).toHaveValue('Parking permit');

    fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    fireEvent.click(screen.getByRole('button', { name: /^Discard/ }));
    await waitFor(() => expect(statement()).not.toBeInTheDocument());
    expect(question()).not.toBeInTheDocument();
  });

  it('closes at once on Cancel', async () => {
    await emptyWorkspace();
    await openComposer('Parking permit');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(statement()).not.toBeInTheDocument();
    expect(question()).not.toBeInTheDocument();
  });

  it('still asks after a save that failed', async () => {
    await emptyWorkspace({ memoryCreate: refuse('database is locked') });
    await openComposer('Parking permit');
    submitComposer();
    await waitFor(() => expect(toast.error).toHaveBeenCalled());

    pressEscape();
    expect(question()).toBeInTheDocument();
    expect(statement()).toHaveValue('Parking permit');
  });

  it('asks before leaving the page throws typed text away', async () => {
    const { router } = await emptyWorkspace();
    await openComposer('Parking permit');

    await act(() => router.navigate('/elsewhere'));
    expect(question()).toBeInTheDocument();
    expect(router.state.location.pathname).toBe('/memory');
    fireEvent.click(screen.getByRole('button', { name: 'Keep editing' }));
    expect(question()).not.toBeInTheDocument();
    expect(statement()).toHaveValue('Parking permit');

    await act(() => router.navigate('/elsewhere'));
    fireEvent.click(screen.getByRole('button', { name: /^Discard/ }));
    expect(await screen.findByText('Elsewhere')).toBeInTheDocument();
  });

  it('lets the page go without asking when nothing typed would be lost', async () => {
    const { router } = await emptyWorkspace();
    await openComposer('Parking permit');
    // The Memory shortcut pressed on the Memory page goes nowhere.
    await act(() => router.navigate('/memory'));
    expect(question()).not.toBeInTheDocument();

    submitComposer();
    await waitFor(() => expect(statement()).not.toBeInTheDocument());
    await act(() => router.navigate('/elsewhere'));
    expect(screen.getByText('Elsewhere')).toBeInTheDocument();
    expect(question()).not.toBeInTheDocument();
  });
});

describe('what a memory is shown as', () => {
  it('marks expired, scheduled and replaced memories on the row and in the details', async () => {
    const expired = memory({ id: 'a', label: 'Old plan', validUntil: '2000-01-01T00:00:00Z' });
    renderWorkspace({
      memoryListCatalog: catalogOf([
        expired,
        memory({ id: 'b', label: 'Next plan', validFrom: '2999-01-01T00:00:00Z' }),
        memory({ id: 'c', label: 'Past wording', supersededBy: 'd' }),
        memory({ id: 'd', label: 'Current plan', validFrom: '2000-01-01T00:00:00Z', validUntil: '2999-01-01T00:00:00Z' }),
      ]),
      memoryGetDetail: ok({ item: expired, revisions: [] }),
    });
    await screen.findByText('Old plan');
    const rows = rowLabels();
    expect(rows[0]).toContain('Expired');
    expect(rows[1]).toContain('Scheduled');
    expect(rows[2]).toContain('Replaced');
    expect(rows[3]).not.toMatch(/Expired|Scheduled|Replaced/);

    fireEvent.click(openRow('Old plan'));
    expect(await within(details()).findByText('Expired')).toBeInTheDocument();
  });

  it('shows no sensitivity on a memory that is never shared', async () => {
    const item = memory({ id: 'a', label: 'Private note', scope: 'conversation', spaceSensitivity: 'restricted' });
    renderWorkspace({
      memoryListCatalog: catalogOf([
        item,
        memory({ id: 'b', label: 'Course note', scope: 'course', spaceSensitivity: 'restricted' }),
      ]),
      memoryGetDetail: ok({ item, revisions: [] }),
    });
    await screen.findByText('Private note');
    rowLabels().forEach((row) => expect(row).not.toContain('Restricted'));

    fireEvent.click(openRow('Private note'));
    await within(details()).findByRole('button', { name: 'Correct' });
    expect(within(details()).queryByText('Restricted')).not.toBeInTheDocument();
  });

  it('says what each connected app can do with a memory', async () => {
    const item = memory({ id: 'a', label: 'Likes tea' });
    const client = (clientId: string, canRead: boolean, canSync: boolean, blockReason: string | null) =>
      ({ clientId, clientName: clientId, canRead, canSync, blockReason });
    renderWorkspace({
      memoryListCatalog: catalogOf([item]),
      memoryGetDetail: ok({ item, revisions: [] }),
      hubPreviewMemoryAccess: ok([
        client('both', true, true, null),
        client('sync', false, true, null),
        client('neither', false, false, 'not_current'),
        client('recall', true, false, null),
      ]),
    });
    fireEvent.click(await screen.findByText('Likes tea'));
    const row = async (name: string) => (await screen.findByText(name)).closest('li');

    expect(await row('both')).toHaveTextContent('Can recall and sync');
    expect(await row('sync')).toHaveTextContent('Can sync');
    expect(await row('neither')).toHaveTextContent('Not in use right now');
    expect(await row('recall')).toHaveTextContent(/Can recall$/);
  });

  it('calls a space archived only once the spaces have loaded', async () => {
    const item = memory({ id: 'a', label: 'Runs on Sundays', scope: 'space', spaceId: 'sp', spaceName: 'Health' });
    let finish: (value: unknown) => void = () => {};
    renderWorkspace({
      memoryGetSummaryCounts: vi.fn(() => new Promise((resolve) => { finish = resolve; })) as never,
      memoryListCatalog: catalogOf([item]),
      memoryGetDetail: ok({ item, revisions: [] }),
    });
    fireEvent.click(await screen.findByText('Runs on Sundays'));
    const scope = await screen.findByRole('combobox', { name: 'Change memory scope' });
    expect(scope).toHaveTextContent('Space: Health');
    expect(scope).not.toHaveTextContent('archived');

    await act(async () => finish({
      ok: true,
      data: { active: 1, personal: 0, needsVerification: 0, expiringSoon: 0, archived: 0, bySpace: [] },
    }));
    await waitFor(() => expect(scope).toHaveTextContent('Space: Health (archived)'));
  });

  it('does not call the newest wording of a forgotten memory current', async () => {
    const item = memory({ id: 'new', label: 'Plays go', forgotten: true });
    renderWorkspace({
      memoryListCatalog: catalogOf([item]),
      memoryGetDetail: ok({
        item,
        revisions: [
          { id: 'new', label: 'Plays go', state: 'active', learnedAt: item.learnedAt, supersededBy: null },
          { id: 'old', label: 'Plays chess', state: 'superseded', learnedAt: item.learnedAt, supersededBy: 'new' },
        ],
      }),
    });
    fireEvent.click(await screen.findByText('Plays go'));
    expect(await screen.findByText(/· Forgotten$/, { selector: 'aside li p' })).toBeInTheDocument();
    expect(screen.getByText(/· Replaced$/, { selector: 'aside li p' })).toBeInTheDocument();
    expect(screen.queryByText(/· Current$/)).not.toBeInTheDocument();
  });

  it('does not claim to be device-only when the Hub status is unknown', async () => {
    renderWorkspace({ hubGetHostStatus: refuse('database is locked') });
    expect(await screen.findByText('Hub status unavailable')).toBeInTheDocument();
    expect(screen.queryByText('On this device only')).not.toBeInTheDocument();
  });
});

describe('changing memories', () => {
  it('runs one quick action at a time', async () => {
    const memoryApplyCommand = vi.fn(() => new Promise(() => {}));
    renderWorkspace({
      memoryListCatalog: catalogOf([memory({ id: 'a', label: 'First' }), memory({ id: 'b', label: 'Second' })]),
      memoryApplyCommand: memoryApplyCommand as never,
    });
    await screen.findByText('First');
    const [first, second] = screen.getAllByRole('button', { name: 'Check' });
    fireEvent.click(first);

    await waitFor(() => expect(second).toBeDisabled());
    expect(first).toBeDisabled();
  });

  it('offers each selected memory only what can be done to it', async () => {
    const memoryBulkCommand = ok({ updatedCount: 1, skippedIds: [] });
    renderWorkspace({
      memoryListCatalog: catalogOf([
        memory({ id: 'gone', label: 'Forgotten one', forgotten: true }),
        memory({ id: 'later', label: 'Scheduled one', validFrom: '2999-01-01T00:00:00Z' }),
        memory({ id: 'old', label: 'Replaced one', state: 'superseded', supersededBy: 'new' }),
      ]),
      memoryBulkCommand,
    });
    fireEvent.click(await screen.findByRole('button', { name: /Archived & forgotten/ }));
    const tick = async (label: string) =>
      fireEvent.click(await screen.findByRole('checkbox', { name: `Select memory ${label}` }));

    await tick('Replaced one');
    expect(await screen.findByText('Replaced memories can’t be changed.')).toBeInTheDocument();

    await tick('Forgotten one');
    await tick('Scheduled one');
    const bar = screen.getByText('3 selected').parentElement as HTMLElement;
    expect(within(bar).getByRole('button', { name: 'Check 1' })).toBeEnabled();
    expect(within(bar).getByRole('button', { name: 'Forget 1' })).toBeEnabled();
    fireEvent.click(within(bar).getByRole('button', { name: 'Restore 1' }));
    await waitFor(() => expect(memoryBulkCommand).toHaveBeenCalledWith(
      expect.objectContaining({ action: 'restore', memoryIds: ['gone'] }),
    ));
  });

  it('says restored, and why some could not be', async () => {
    renderWorkspace({
      memoryListCatalog: catalogOf([
        memory({ id: 'a', label: 'First', forgotten: true }),
        memory({ id: 'b', label: 'Second', forgotten: true }),
      ]),
      memoryBulkCommand: ok({ updatedCount: 1, skippedIds: ['b'] }),
    });
    fireEvent.click(await screen.findByRole('button', { name: /Archived & forgotten/ }));
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Select memory First' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Select memory Second' }));
    const bar = screen.getByText('2 selected').parentElement as HTMLElement;
    fireEvent.click(within(bar).getByRole('button', { name: 'Restore' }));

    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('Restored 1 memory', {
      message: expect.stringMatching(/replaced by a correction or removed on the Hub/),
    }));
  });
});

describe('the details panel over the list', () => {
  const originalMatchMedia = globalThis.matchMedia;
  const narrowWindow = () => {
    vi.stubGlobal('matchMedia', (query: string) => ({
      ...originalMatchMedia(query),
      matches: query === 'not all and (min-width: 64rem)',
    }));
  };
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
    Element.prototype.hasPointerCapture = () => false;
    vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
  });
  afterEach(() => vi.unstubAllGlobals());

  const item = memory({ id: 'a', label: 'Likes tea' });
  const openDetails = async () => {
    renderWorkspace({ memoryListCatalog: catalogOf([item]), memoryGetDetail: ok({ item, revisions: [] }) });
    await screen.findByText('Likes tea');
    const row = openRow('Likes tea');
    act(() => row.focus());
    fireEvent.click(row);
    await within(details()).findByRole('button', { name: 'Correct' });
    return row;
  };

  it('takes focus, closes on Escape and hands focus back to its row', async () => {
    narrowWindow();
    const row = await openDetails();
    expect(details()).toHaveFocus();

    fireEvent.keyDown(details(), { key: 'Escape' });
    expect(queryDetails()).not.toBeInTheDocument();
    expect(row).toHaveFocus();
  });

  it('leaves Escape to a select that is open above it', async () => {
    narrowWindow();
    await openDetails();
    fireEvent.keyDown(screen.getByRole('combobox', { name: 'Change memory scope' }), { key: 'ArrowDown' });
    await screen.findByRole('listbox');

    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' });
    expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
    expect(queryDetails()).toBeInTheDocument();
  });

  it('leaves focus alone when the panel sits beside the list', async () => {
    const row = await openDetails();
    expect(row).toHaveFocus();
    fireEvent.keyDown(row, { key: 'Escape' });
    expect(details()).toBeInTheDocument();
  });
});

describe('the proposals inbox', () => {
  const proposal = (id: string, overrides: Record<string, unknown> = {}) => ({
    id, clientId: 'c1', clientName: 'Laptop', operationId: id, proposalKind: 'remember', reviseAction: null,
    targetMemoryId: null, targetMemoryStatement: null, statement: `Fact ${id}`, reason: null, kind: 'user_fact',
    scope: 'personal', vaultId: null, vaultName: null, validFrom: null, validUntil: null, evidenceRefs: [],
    evidenceTrust: 'owner', provenanceTrust: 'client', state: 'pending', originInstance: null,
    createdAt: '2026-12-20T12:00:00Z', decidedAt: null,
    ...overrides,
  });
  const page = (items: unknown[], nextCursor: string | null = null) =>
    ({ ok: true, data: { items, nextCursor, totalPending: items.length } });
  const failure = { ok: false, error: 'hub offline' };

  const openInbox = async (hubListProposals: unknown) => {
    const utils = renderWorkspace({
      hubPendingProposalCount: ok(1),
      hubListProposals: hubListProposals as never,
    });
    fireEvent.click(await screen.findByRole('button', { name: 'Review inbox' }));
    return utils;
  };

  it('offers a retry when nothing could be loaded', async () => {
    const list = vi.fn().mockResolvedValue(failure);
    await openInbox(list);
    expect(await screen.findByText('Could not load proposals: hub offline')).toBeInTheDocument();

    list.mockResolvedValue(page([proposal('p1')]));
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Fact p1')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('keeps the cards it has when a refresh fails', async () => {
    const list = vi.fn().mockResolvedValue(page([proposal('p1')]));
    const { queryClient } = await openInbox(list);
    await screen.findByText('Fact p1');

    list.mockResolvedValue(failure);
    await act(() => queryClient.invalidateQueries({ queryKey: ['hubProposals'] }));

    expect(await screen.findByText('Could not load proposals: hub offline')).toBeInTheDocument();
    expect(screen.getByText('Fact p1')).toBeInTheDocument();
    list.mockResolvedValue(page([proposal('p1')]));
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
  });

  it('keeps the cards it has when the next page fails, and retries that page', async () => {
    let failed = false;
    const list = vi.fn(async (_state: string, _limit: number, cursor: string | null) => {
      if (cursor === null) return page([proposal('p1')], 'next');
      if (!failed) {
        failed = true;
        return failure;
      }
      return page([proposal('p2')]);
    });
    await openInbox(list);
    fireEvent.click(await screen.findByRole('button', { name: 'Load more proposals' }));

    expect(await screen.findByText('Could not load proposals: hub offline')).toBeInTheDocument();
    expect(screen.getByText('Fact p1')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Fact p2')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('shows how long a proposed memory lasts, where it came from and what it rests on', async () => {
    await openInbox(vi.fn().mockResolvedValue(page([proposal('p1', {
      proposalKind: 'revise', reviseAction: 'correct', targetMemoryId: 'mem_9', originInstance: 'mac-mini',
      validFrom: new Date(2026, 9, 20).toISOString(),
      validUntil: new Date(2026, 9, 22, 23, 59, 59, 999).toISOString(),
      evidenceRefs: ['doc:lease', 'doc:email'],
    })])));
    const card = (await screen.findByText('Fact p1')).closest('li') as HTMLElement;
    expect(card).toHaveTextContent('Target memory: mem_9');
    expect(card).toHaveTextContent('From 2026-10-20 · Until 2026-10-22');
    expect(card).toHaveTextContent('From Laptop · via mac-mini');
    expect(card).toHaveTextContent('2 evidence sources');
    expect(within(card).getByText('doc:lease')).toBeInTheDocument();
  });

  it('claims no scope for a proposal that names none', async () => {
    await openInbox(vi.fn().mockResolvedValue(page([proposal('p1', { proposalKind: 'revise', scope: null })])));
    const card = (await screen.findByText('Fact p1')).closest('li') as HTMLElement;
    expect(within(card).queryByText('Space')).not.toBeInTheDocument();
    expect(within(card).queryByText('Personal')).not.toBeInTheDocument();
  });
});
