import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { createTestApi } from '@/tests/apiClient';
import { deferred } from '@/tests/deferred';

import { useReviewThread, type UseReviewThreadOptions } from '../useReviewThread';

const mocks = vi.hoisted(() => ({
  store: { createConversation: vi.fn(), deleteConversation: vi.fn() },
}));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: typeof mocks.store) => unknown) => select(mocks.store),
  useOptionalConversationsStore: (select: (state: typeof mocks.store) => unknown) => select(mocks.store),
}));

const ROOT = '/code/lattice';
const backend = {
  listConversationsExplorer: vi.fn(),
  listConversations: vi.fn(),
  getConversation: vi.fn(),
  setConversationExplorerRoot: vi.fn(),
  gitReviewBindConversation: vi.fn(),
};

const thread = (id: string, updatedAt: string, reviewId: string | null = 'r1') => ({
  id,
  title: id,
  updatedAt,
  explorerRoot: ROOT,
  reviewId,
});
const list = (...conversations: unknown[]) => ({ ok: true, data: { conversations } });
const options = (overrides: Partial<UseReviewThreadOptions> = {}): UseReviewThreadOptions => ({
  reviewId: 'r1',
  root: ROOT,
  title: 'Fix the parser',
  autoCreate: true,
  ...overrides,
});

let client: QueryClient;
let api: ApiClient;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

/** A conversation as the store makes it: opened in /chat, bound to nothing. */
function creates(id: string) {
  mocks.store.createConversation.mockImplementation(async (title: string) => {
    conversationUiStore.setState({ activeConversationId: id });
    client.setQueryData(conversationKeys.detail(id), { id, title, updatedAt: '2026-12-11T09:05:00Z', explorerRoot: null, reviewId: null });
    return id;
  });
}

/**
 * The backend as it answers while a thread is made: no thread for this review
 * until the review has been bound, `id` after. Counting calls would break the
 * day a read is added; this holds whenever and however often the list is read.
 */
function serveThreads(id: string, others: unknown[] = []) {
  let bound = false;
  backend.gitReviewBindConversation.mockImplementation(async () => {
    bound = true;
    return { ok: true, data: null };
  });
  backend.listConversationsExplorer.mockImplementation(async () =>
    list(...others, ...(bound ? [thread(id, '2026-12-11T09:05:00Z')] : [])),
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  api = createTestApi(backend);
  conversationUiStore.setState({ activeConversationId: 'chat-main-1' });
  mocks.store.deleteConversation.mockResolvedValue(true);
  backend.setConversationExplorerRoot.mockResolvedValue({ ok: true, data: null });
  backend.gitReviewBindConversation.mockResolvedValue({ ok: true, data: null });
  backend.getConversation.mockResolvedValue({ ok: true, data: { conversation: null } });
});

describe("a review's threads", () => {
  it('lists those bound to this review, the one written to last first', async () => {
    backend.listConversationsExplorer.mockResolvedValue(
      list(thread('old', '2026-12-01T00:00:00Z'), thread('other', '2026-12-10T00:00:00Z', 'r2'), thread('new', '2026-12-09T00:00:00Z'), thread('folder', '2026-12-08T00:00:00Z', null)),
    );
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.activeId).toBe('new'));
    expect(result.current.threads.map((item) => item.id)).toEqual(['new', 'old']);
    expect(result.current.preparing).toBe(false);
    expect(mocks.store.createConversation).not.toHaveBeenCalled();
  });

  it('selects another thread, and deletes one', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list(thread('a', '2026-12-01T00:00:00Z'), thread('b', '2026-12-02T00:00:00Z')));
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.activeId).toBe('b'));
    act(() => result.current.select('a'));
    expect(result.current.activeId).toBe('a');
    await act(async () => {
      expect(await result.current.remove('a')).toBe(true);
    });
    expect(mocks.store.deleteConversation).toHaveBeenCalledWith('a');
    await waitFor(() => expect(result.current.activeId).toBe('b'));
  });

  it('does not select a conversation in /chat', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list(thread('a', '2026-12-01T00:00:00Z')));
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.activeId).toBe('a'));
    expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');
  });
});

describe('making the first thread', () => {
  it('starts a titled thread in General, binds its folder and then the review, and leaves /chat where it was', async () => {
    serveThreads('fresh', [thread('elsewhere', '2026-12-01T00:00:00Z', 'r2')]);
    creates('fresh');
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    expect(result.current.preparing).toBe(true);

    await waitFor(() => expect(result.current.activeId).toBe('fresh'));
    const [title, space] = mocks.store.createConversation.mock.calls[0] as [string, string];
    expect(title).toMatch(/^Fix the parser · /);
    expect(space).toBe(GENERAL_SPACE_ID);
    expect(backend.setConversationExplorerRoot).toHaveBeenCalledWith('fresh', ROOT);
    expect(backend.gitReviewBindConversation).toHaveBeenCalledWith('fresh', 'r1');
    // The folder is bound first, as Explorer binds it; the review last.
    expect(backend.setConversationExplorerRoot.mock.invocationCallOrder[0]).toBeLessThan(
      backend.gitReviewBindConversation.mock.invocationCallOrder[0] ?? 0,
    );
    expect(client.getQueryData(conversationKeys.detail('fresh'))).toMatchObject({ explorerRoot: ROOT, reviewId: 'r1' });
    expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');
    expect(result.current.preparing).toBe(false);
  });

  it('binds a review that has no folder to the review alone', async () => {
    serveThreads('fresh');
    creates('fresh');
    renderHook(() => useReviewThread(options({ root: null })), { wrapper });
    await waitFor(() => expect(backend.gitReviewBindConversation).toHaveBeenCalledWith('fresh', 'r1'));
    expect(backend.setConversationExplorerRoot).not.toHaveBeenCalled();
  });

  it('makes nothing while the chat is collapsed', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list());
    const { result } = renderHook(() => useReviewThread(options({ autoCreate: false })), { wrapper });
    await waitFor(() => expect(backend.listConversationsExplorer).toHaveBeenCalled());
    await waitFor(() => expect(result.current.preparing).toBe(false));
    expect(mocks.store.createConversation).not.toHaveBeenCalled();
    expect(result.current.activeId).toBeNull();
  });

  it('tries the review binding once more before giving up on it', async () => {
    serveThreads('fresh');
    backend.gitReviewBindConversation.mockResolvedValueOnce({ ok: false, error: 'database is busy' });
    creates('fresh');
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.activeId).toBe('fresh'));
    expect(backend.gitReviewBindConversation).toHaveBeenCalledTimes(2);
    expect(mocks.store.deleteConversation).not.toHaveBeenCalled();
    expect(result.current.error).toBeNull();
  });

  it('deletes a thread that could not be bound to its review, and says why', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list());
    backend.gitReviewBindConversation.mockResolvedValue({ ok: false, error: 'That review is gone.' });
    creates('loose');
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.error).toBe('That review is gone.'));
    expect(mocks.store.deleteConversation).toHaveBeenCalledWith('loose');
    expect(result.current.preparing).toBe(false);
    expect(result.current.activeId).toBeNull();
    expect(mocks.store.createConversation).toHaveBeenCalledTimes(1);
    expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');
  });

  it('says why when the folder cannot be bound, and tries again on request', async () => {
    serveThreads('loose');
    backend.setConversationExplorerRoot.mockResolvedValueOnce({ ok: false, error: 'That folder is gone.' });
    creates('loose');
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.error).toBe('That folder is gone.'));
    expect(mocks.store.deleteConversation).toHaveBeenCalledWith('loose');

    act(() => result.current.retry());
    await waitFor(() => expect(mocks.store.createConversation).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.error).toBeNull());
  });

  it('reports a thread list that could not be read, and makes nothing', async () => {
    backend.listConversationsExplorer.mockResolvedValue({ ok: false, error: 'unused' });
    backend.listConversations.mockResolvedValue({ ok: false, error: 'conversations unavailable' });
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(result.current.error).toBe('conversations unavailable'));
    expect(result.current.preparing).toBe(false);
    expect(mocks.store.createConversation).not.toHaveBeenCalled();
  });
});

describe('the thread the next message goes to', () => {
  it('is the one shown, without making another', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list(thread('a', '2026-12-01T00:00:00Z')));
    const { result } = renderHook(() => useReviewThread(options({ autoCreate: false })), { wrapper });
    await waitFor(() => expect(result.current.activeId).toBe('a'));
    await act(async () => {
      expect(await result.current.ensureActive()).toBe('a');
    });
    expect(mocks.store.createConversation).not.toHaveBeenCalled();
  });

  it('is made when the review has none, even with the chat collapsed', async () => {
    serveThreads('fresh');
    creates('fresh');
    const { result } = renderHook(() => useReviewThread(options({ autoCreate: false })), { wrapper });
    await waitFor(() => expect(result.current.preparing).toBe(false));
    await act(async () => {
      expect(await result.current.ensureActive()).toBe('fresh');
    });
    expect(backend.gitReviewBindConversation).toHaveBeenCalledWith('fresh', 'r1');
  });

  it('is found when the list has not landed yet, so a thread that exists is not made twice', async () => {
    backend.listConversationsExplorer.mockResolvedValue(list(thread('a', '2026-12-01T00:00:00Z')));
    const { result } = renderHook(() => useReviewThread(options({ autoCreate: false })), { wrapper });
    await act(async () => {
      expect(await result.current.ensureActive()).toBe('a');
    });
    expect(mocks.store.createConversation).not.toHaveBeenCalled();
  });

  it('shares one new thread between the chat opening and a send asking for it', async () => {
    serveThreads('fresh');
    const gate = deferred<void>();
    mocks.store.createConversation.mockImplementation(async (title: string) => {
      await gate.promise;
      conversationUiStore.setState({ activeConversationId: 'fresh' });
      client.setQueryData(conversationKeys.detail('fresh'), { id: 'fresh', title, updatedAt: '2026-12-11T09:05:00Z', explorerRoot: null, reviewId: null });
      return 'fresh';
    });
    const { result } = renderHook(() => useReviewThread(options()), { wrapper });
    await waitFor(() => expect(mocks.store.createConversation).toHaveBeenCalledTimes(1));

    let asked!: Promise<string | null>;
    act(() => {
      asked = result.current.create();
    });
    gate.resolve();
    await act(async () => {
      expect(await asked).toBe('fresh');
    });
    expect(mocks.store.createConversation).toHaveBeenCalledTimes(1);
  });
});
