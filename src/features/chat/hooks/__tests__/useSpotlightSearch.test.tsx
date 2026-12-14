import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';

import { SPOTLIGHT_PAGE_SIZE, useSpotlightSearch } from '@/features/chat/hooks/useSpotlightSearch';

const api = vi.hoisted(() => ({ listConversationsExplorer: vi.fn(), listMessageBookmarks: vi.fn() }));
vi.mock('@/lib/api', () => ({ VaultAPI: api, default: api }));

const chat = { id: 'c1', title: 'Canopy notes', explorerRoot: null };
const explorerThread = { id: 'c2', title: 'Folder thread', explorerRoot: '/notes' };
const tutorChat = { id: 'c3', title: 'Tutor chat', programId: 'course-1' };
const bookmark = { conversationId: 'c1', messageId: 'm1' };

function renderSpotlight(initialProps: { query: string; isOpen: boolean; limit?: number }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return renderHook(({ query, isOpen, limit }) => useSpotlightSearch(query, isOpen, limit), { initialProps, wrapper });
}

beforeEach(() => {
  vi.clearAllMocks();
  api.listConversationsExplorer.mockResolvedValue({ ok: true, data: { conversations: [chat, explorerThread, tutorChat] } });
  api.listMessageBookmarks.mockResolvedValue({ ok: true, data: { bookmarks: [bookmark] } });
});

it('reads nothing while the spotlight is closed', () => {
  const { result } = renderSpotlight({ query: 'canopy', isOpen: false });
  expect(result.current).toEqual({
    isLoading: false,
    isFetchingMore: false,
    hasMore: false,
    conversations: [],
    bookmarks: [],
  });
  expect(api.listConversationsExplorer).not.toHaveBeenCalled();
});

it('searches chats and bookmarks with the trimmed query and leaves Explorer threads out', async () => {
  const { result } = renderSpotlight({ query: '  canopy ', isOpen: true });
  expect(result.current.isLoading).toBe(true);
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(api.listConversationsExplorer).toHaveBeenCalledWith({
    spaceId: null, query: 'canopy', savedOnly: null, bookmarkedOnly: null, pinnedOnly: null, hasMessageBookmarks: null,
    includeArchived: true, limit: SPOTLIGHT_PAGE_SIZE, offset: 0,
  });
  expect(api.listMessageBookmarks).toHaveBeenCalledWith({ conversationId: null, query: 'canopy', limit: SPOTLIGHT_PAGE_SIZE, offset: 0 });
  expect(result.current.conversations).toEqual([chat]);
  expect(result.current.bookmarks).toEqual([bookmark]);
  expect(result.current.hasMore).toBe(false);
});

it('reports hasMore when the page limit is reached and loads larger limits on demand', async () => {
  const manyChats = Array.from({ length: SPOTLIGHT_PAGE_SIZE }, (_, i) => ({
    id: `c-${i}`,
    title: `Chat ${i}`,
    explorerRoot: null,
  }));
  api.listConversationsExplorer.mockResolvedValue({ ok: true, data: { conversations: manyChats } });

  const { result, rerender } = renderSpotlight({ query: 'notes', isOpen: true, limit: SPOTLIGHT_PAGE_SIZE });
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(result.current.hasMore).toBe(true);

  rerender({ query: 'notes', isOpen: true, limit: SPOTLIGHT_PAGE_SIZE * 2 });
  await waitFor(() =>
    expect(api.listConversationsExplorer).toHaveBeenLastCalledWith(
      expect.objectContaining({ limit: SPOTLIGHT_PAGE_SIZE * 2 }),
    ),
  );
});

it('shows a failed read as no results', async () => {
  api.listConversationsExplorer.mockResolvedValue({ ok: false, error: 'offline' });
  api.listMessageBookmarks.mockResolvedValue({ ok: false, error: 'offline' });
  const { result } = renderSpotlight({ query: '', isOpen: true });
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(result.current).toEqual({
    isLoading: false,
    isFetchingMore: false,
    hasMore: false,
    conversations: [],
    bookmarks: [],
  });
});

it('shows the last answer at once when it opens again, and reads it again behind it', async () => {
  const { result, rerender } = renderSpotlight({ query: 'canopy', isOpen: true });
  await waitFor(() => expect(result.current.conversations).toEqual([chat]));
  rerender({ query: 'canopy', isOpen: false });
  rerender({ query: 'canopy', isOpen: true });
  expect(result.current.isLoading).toBe(false);
  expect(result.current.conversations).toEqual([chat]);
  await waitFor(() => expect(api.listConversationsExplorer).toHaveBeenCalledTimes(2));
});
