import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { createMemoryRouter, MemoryRouter, RouterProvider, useNavigate, useSearchParams } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { JournalWorkspace } from '@/features/journal/components/JournalWorkspace';

const { listJournals, createJournal, deleteJournal } = vi.hoisted(() => ({
  listJournals: vi.fn(),
  createJournal: vi.fn(),
  deleteJournal: vi.fn(),
}));

vi.mock('@/lib/api', () => ({ default: { listJournals, createJournal, deleteJournal }, VaultAPI: { listJournals, createJournal, deleteJournal } }));
vi.mock('@/features/journal/hooks/useWeeklySynthesisCandidatesQuery', () => ({
  useWeeklySynthesisCandidatesQuery: () => ({ data: { total: 0 }, refetch: vi.fn() }),
}));
vi.mock('@/features/palette/hooks/useRegisterPaletteCommands', () => ({ useRegisterPaletteCommands: vi.fn() }));
vi.mock('@/shared/conversations/conversationsStore', () => ({ useConversationsStore: () => vi.fn() }));
vi.mock('@/features/journal/hooks/useJournalEntries', () => ({
  useJournalEntries: () => ({
    entries: [], pinnedIds: new Set(), selectedId: null, setSelectedId: vi.fn(),
    selectedMessages: [], selectedMessagesLoading: false,
    removeEntry: vi.fn(), reload: vi.fn(), search: '', setSearch: vi.fn(),
    filter: 'all', setFilter: vi.fn(), isLoading: false, loadError: null,
    togglePinned: vi.fn(),
  }),
}));
vi.mock('@/features/journal/hooks/useJournalNote', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/features/journal/hooks/useJournalNote')>()),
  UNTITLED_PAGE: 'Untitled page',
  useJournalNote: () => ({
    activeNote: null, pages: [], isLoadingNote: false, loadError: null, saveError: null,
    hasPendingChanges: false, isSavingNow: false, updateNote: vi.fn(), saveNow: vi.fn(),
    selectPage: vi.fn(), createPage: vi.fn(), renamePage: vi.fn(), deletePage: vi.fn(),
    refreshPages: vi.fn(), deleteActiveNote: vi.fn(),
  }),
}));
vi.mock('@/features/journal/hooks/useJournalSources', () => ({
  useJournalSources: () => ({ summaries: [], isLoading: false, scannedConversationCount: 0 }),
}));
vi.mock('@/features/journal/hooks/useJournalNavigationGuard', () => ({ useJournalNavigationGuard: vi.fn() }));
vi.mock('@/features/journal/components/EntryEditor', () => ({ EntryEditor: () => null }));
vi.mock('@/features/journal/components/EntryList', () => ({
  EntryList: ({ onDeleteJournal }: { onDeleteJournal: () => Promise<void> }) =>
    <button onClick={() => void onDeleteJournal()}>Delete journal</button>,
}));
vi.mock('@/features/journal/components/PageList', () => ({ pageTitle: (page: { title: string }) => page.title }));

function LocationProbe() {
  const navigate = useNavigate();
  const [params] = useSearchParams();
  return <>
    <button onClick={() => navigate('/journals')}>Open Journal</button>
    <output data-testid="journal-id">{params.get('journalSpaceId') ?? ''}</output>
  </>;
}

function renderWorkspace(children?: ReactNode, initialEntry = '/journals') {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter initialEntries={[initialEntry]}>
      <LocationProbe />
      {children}
      <JournalWorkspace />
    </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe('JournalWorkspace first-run creation', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('shares an in-progress initial journal creation with the empty-state button', async () => {
    const journals: Array<{ id: string; name: string; isArchived: boolean }> = [];
    listJournals.mockImplementation(async () => ({ ok: true, data: journals }));
    let resolveCreate: ((value: unknown) => void) | undefined;
    createJournal.mockImplementation(() => new Promise(resolve => { resolveCreate = resolve; }));
    renderWorkspace();

    await waitFor(() => expect(createJournal).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole('button', { name: 'New journal' }));
    expect(createJournal).toHaveBeenCalledTimes(1);

    const created = {
      id: 'journal-created-once', name: 'Journal 1', isArchived: false,
    };
    journals.push(created);
    resolveCreate?.({ ok: true, data: created });
    await waitFor(() => expect(screen.getByTestId('journal-id').textContent).toBe('journal-created-once'));
  });

  it('chooses an unused name when archived journals are the only existing journals', async () => {
    const journals: Array<{ id: string; name: string; isArchived: boolean }> = [{
      id: 'archived-journal', name: 'Old journal', isArchived: true,
    }];
    listJournals.mockImplementation(async () => ({ ok: true, data: journals }));
    createJournal.mockImplementation(async (request: { name: string }) => {
      const created = { id: 'new-journal', name: request.name, isArchived: false };
      journals.push(created);
      return { ok: true, data: created };
    });
    renderWorkspace();
    await screen.findByRole('button', { name: 'New journal' });

    fireEvent.click(screen.getByRole('button', { name: 'New journal' }));

    await waitFor(() => expect(createJournal).toHaveBeenCalledWith(expect.objectContaining({ name: 'Journal 2' })));
    await waitFor(() => expect(screen.getByTestId('journal-id').textContent).toBe('new-journal'));
  });

  it('shows manual creation errors in the empty state', async () => {
    listJournals.mockResolvedValue({ ok: true, data: [{
      id: 'archived-journal', name: 'Old journal', isArchived: true,
    }] });
    createJournal.mockResolvedValue({ ok: false, error: 'storage unavailable' });
    renderWorkspace();
    await screen.findByRole('button', { name: 'New journal' });

    fireEvent.click(screen.getByRole('button', { name: 'New journal' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('storage unavailable');
  });

  it('restores the existing journal when navigation opens the workspace again', async () => {
    listJournals.mockResolvedValue({ ok: true, data: [{
      id: 'saved-journal', name: 'Saved journal', isArchived: false,
    }] });
    renderWorkspace();
    await waitFor(() => expect(screen.getByTestId('journal-id')).toHaveTextContent('saved-journal'));

    fireEvent.click(screen.getByRole('button', { name: 'Open Journal' }));

    await waitFor(() => expect(screen.getByTestId('journal-id')).toHaveTextContent('saved-journal'));
    expect(createJournal).not.toHaveBeenCalled();
    expect(screen.queryByText('Start a journal.')).not.toBeInTheDocument();
  });

  it('opens the existing journal when Journal is pressed while its redirect is still pending', async () => {
    let resolveList: ((value: unknown) => void) | undefined;
    listJournals.mockImplementationOnce(() => new Promise(resolve => { resolveList = resolve; }));
    const saved = { ok: true, data: [{ id: 'saved-journal', name: 'Saved journal', isArchived: false }] };
    listJournals.mockResolvedValue(saved);
    const router = createMemoryRouter(
      [{ path: '/journals', element: <><LocationProbe /><JournalWorkspace /></> }],
      { initialEntries: ['/journals'] },
    );
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(listJournals).toHaveBeenCalledTimes(1));

    // Both navigations land before React renders either, so the screen goes
    // from /journals to /journals and never sees the redirect between them.
    await act(async () => {
      resolveList?.(saved);
      await vi.waitFor(() => expect(router.state.location.search).toBe('?journalSpaceId=saved-journal'));
      await router.navigate('/journals');
    });

    await waitFor(() => expect(screen.getByTestId('journal-id')).toHaveTextContent('saved-journal'));
  });

  it('keeps the workspace empty after the last journal is deleted', async () => {
    let journals = [{ id: 'last-journal', name: 'Last journal', isArchived: false }];
    listJournals.mockImplementation(async () => ({ ok: true, data: journals }));
    deleteJournal.mockImplementation(async () => {
      journals = [];
      return { ok: true, data: null };
    });
    createJournal.mockResolvedValue({ ok: false, error: 'Unexpected automatic replacement' });
    renderWorkspace();
    await waitFor(() => expect(screen.getByTestId('journal-id')).toHaveTextContent('last-journal'));

    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Delete journal' })));

    expect(deleteJournal).toHaveBeenCalledWith({ journalId: 'last-journal' });
    expect(createJournal).not.toHaveBeenCalled();
    expect(await screen.findByText('Start a journal.')).toBeVisible();
    expect(screen.getByTestId('journal-id')).toBeEmptyDOMElement();
  });

  it('finishes initial creation when navigation changes while it is pending', async () => {
    const journals: Array<{ id: string; name: string; isArchived: boolean }> = [];
    listJournals.mockImplementation(async () => ({ ok: true, data: journals }));
    let resolveCreate: ((value: unknown) => void) | undefined;
    createJournal.mockImplementation(() => new Promise(resolve => { resolveCreate = resolve; }));
    renderWorkspace(undefined, '/journals?entryId=old-entry');
    await waitFor(() => expect(createJournal).toHaveBeenCalledTimes(1));

    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Open Journal' })));
    const created = { id: 'first-journal', name: 'Journal 1', isArchived: false };
    journals.push(created);
    resolveCreate?.({ ok: true, data: created });

    await waitFor(() => expect(screen.getByTestId('journal-id')).toHaveTextContent('first-journal'));
    expect(createJournal).toHaveBeenCalledTimes(1);
  });
});
