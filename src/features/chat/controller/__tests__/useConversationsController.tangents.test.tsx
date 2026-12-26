import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { registerScopedConversation } from '@/features/chat/controller/conversationActionHelpers';
import { useConversationsController } from '@/features/chat/controller/useConversationsController';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { VaultAPI } from '@/lib/api';
import { conversationKeys } from '@/shared/conversations/conversationKeys';

const api = VaultAPI as unknown as Record<string, ReturnType<typeof vi.fn>>;
const parent = { id: 'parent', title: 'Main conversation', updatedAt: '2026-10-06T00:00:00Z' };
const message = { id: 'question', conversationId: 'tangent', role: 'user', content: 'Tangent question', status: 'completed', tokens: 2, createdAt: '2026-10-06T00:00:00Z' };

function setup() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return { client, ...renderHook(useConversationsController, { wrapper }) };
}

describe('shared conversation lifecycle with tangents', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    conversationUiStore.setState({ activeConversationId: 'parent', selectedSpaceId: null, filterMode: 'all', searchQuery: '',
      requestedTangent: null,
      composerDraft: 'Main draft', optimisticMessages: new Map(), inFlightGenerations: new Map(), liveRetrieval: new Map(), liveSteps: new Map(), error: null, scopedErrors: new Map(),
      requestedLinkedConversationIds: new Set(), requestedWebSourceConversationIds: new Set(), requestedMembershipDocumentIds: new Set() });
    api.listConversationSpaces = vi.fn().mockResolvedValue({ ok: true, data: [] });
    api.listConversationsExplorer = vi.fn().mockResolvedValue({ ok: true, data: { conversations: [parent] } });
    api.getConversation = vi.fn().mockResolvedValue({ ok: true, data: { conversation: parent } });
    api.getConversationMessages = vi.fn().mockResolvedValue({ ok: true, data: { messages: [], total: 0 } });
    api.listMessageBookmarks = vi.fn().mockResolvedValue({ ok: true, data: { bookmarks: [] } });
    api.listConversationLinkedDocuments = vi.fn().mockResolvedValue({ ok: true, data: [] });
    api.listConversationWebSources = vi.fn().mockResolvedValue({ ok: true, data: [] });
  });

  it('streams into the tangent cache without ever inserting it into a main list or selecting it', async () => {
    api.chatWithConversation = vi.fn().mockResolvedValue({ ok: true, data: { conversationId: 'tangent', messages: [message], contextUsed: 1 } });
    const { result, client } = setup();
    await waitFor(() => expect(result.current.conversations).toHaveLength(1));
    const key = conversationKeys.list({ spaceId: null, filterMode: 'all', searchQuery: '' });
    const seen: string[][] = [];
    const unsubscribe = client.getQueryCache().subscribe(() => {
      seen.push((client.getQueryData<{ id: string }[]>(key) ?? []).map(item => item.id));
    });
    await act(async () => { expect(await result.current.sendMessage('Tangent question', 'tangent')).toBe('answered'); });
    unsubscribe();
    expect(seen.every(ids => !ids.includes('tangent'))).toBe(true);
    expect(client.getQueryData(conversationKeys.messages('tangent'))).toEqual([message]);
    expect(client.getQueryData(conversationKeys.messages('parent'))).toEqual([]);
    expect(conversationUiStore.getState().activeConversationId).toBe('parent');
    expect(conversationUiStore.getState().composerDraft).toBe('Main draft');
  });

  it('does not restore a failed tangent regenerate into the parent composer', async () => {
    api.regenerateResponse.mockResolvedValue({ ok: false, error: 'No model available' });
    const { result, client } = setup();
    client.setQueryData(conversationKeys.messages('tangent'), [message]);
    await act(async () => { expect(await result.current.regenerateResponse('tangent')).toBe('failed'); });
    expect(conversationUiStore.getState().composerDraft).toBe('Main draft');
    expect(conversationUiStore.getState().activeConversationId).toBe('parent');
  });

  it('opens a linked tangent under its parent without adding it to the conversation list', async () => {
    api.getConversation.mockImplementation(async (id: string) => ({ ok: true, data: { conversation: id === 'tangent'
      ? { ...parent, id: 'tangent', tangentParentId: 'parent' } : parent } }));
    const { result } = setup();
    await act(async () => { await result.current.selectConversation('tangent'); });
    expect(conversationUiStore.getState().activeConversationId).toBe('parent');
    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 'parent', tangentId: 'tangent' });
    expect(result.current.conversations.every(item => item.id !== 'tangent')).toBe(true);
    expect(conversationUiStore.getState().composerDraft).toBe('Main draft');
  });

  it('isolates scoped conversation send and delete failures from global /chat error state', async () => {
    const unregister = registerScopedConversation('tangent');
    try {
      conversationUiStore.setState({ error: 'Global /chat error' });
      api.getConversationMessages = vi.fn().mockResolvedValue({ ok: true, data: { messages: [message], total: 1 } });
      api.chatWithConversation = vi.fn().mockResolvedValue({ ok: false, error: 'Scoped model offline' });
      api.deleteConversationMessage = vi.fn().mockResolvedValue({ ok: false, error: 'Scoped delete refused' });
      const { result, client } = setup();
      client.setQueryData(conversationKeys.messages('tangent'), [message]);

      await act(async () => {
        expect(await result.current.sendMessage('Hello tangent', 'tangent')).toBe('failed');
      });
      expect(conversationUiStore.getState().scopedErrors.get('tangent')).toBe('Scoped model offline');
      expect(conversationUiStore.getState().error).toBe('Global /chat error');

      await act(async () => {
        // Re-seed synchronously before deleteMessage because setup() uses gcTime: 0
        // and tangent has no active messages observer on the root controller.
        client.setQueryData(conversationKeys.messages('tangent'), [message]);
        await result.current.deleteMessage('tangent', 'question');
      });
      expect(conversationUiStore.getState().scopedErrors.get('tangent')).toBe('Scoped delete refused');
      expect(conversationUiStore.getState().error).toBe('Global /chat error');
    } finally {
      unregister();
    }
    expect(conversationUiStore.getState().scopedErrors.has('tangent')).toBe(false);
  });
});
