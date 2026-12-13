import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';

import { DeferredConversationsProvider } from '../DeferredConversationsProvider';

function makeMockApi(): ApiClient {
  return {
    listConversationSpaces: vi.fn().mockResolvedValue({
      ok: true,
      data: [{ id: 'space-42', name: 'Research', isArchived: false }],
    }),
    listConversations: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    listConversationMessages: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    listConversationMessageBookmarks: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    createConversation: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        conversation: {
          id: 'conv-1',
          title: 'Hello',
          updatedAt: '2026-10-01T00:00:00Z',
          spaceId: 'general',
        },
      },
    }),
    moveConversationToSpace: vi.fn().mockResolvedValue({ ok: true, data: null }),
    getConversation: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        conversation: {
          id: 'conv-1',
          title: 'Hello',
          updatedAt: '2026-10-01T00:00:00Z',
          spaceId: 'space-42',
        },
        messages: [],
      },
    }),
  } as unknown as ApiClient;
}

describe('DeferredConversationsProvider', () => {
  beforeEach(() => {
    conversationUiStore.setState({
      selectedSpaceId: null,
      filterMode: 'all',
      searchQuery: '',
      activeConversationId: null,
      composerDraft: null,
      error: null,
    });
  });

  it('renders children immediately, applies sync setters, and forwards async actions once the controller loads', async () => {
    const api = makeMockApi();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    let capturedCreate!: (title: string) => Promise<string>;
    let capturedSetSpace!: (spaceId: string | null) => void;

    function Probe() {
      const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
      const isLoading = useConversationsStore((state) => state.isLoading);
      capturedCreate = useConversationsStore((state) => state.createConversation);
      capturedSetSpace = useConversationsStore((state) => state.setSelectedSpace);
      return (
        <div>
          <span data-testid="space">{selectedSpaceId ?? 'none'}</span>
          <span data-testid="loading">{String(isLoading)}</span>
        </div>
      );
    }

    render(
      <ApiProvider client={api}>
        <QueryClientProvider client={queryClient}>
          <DeferredConversationsProvider>
            <Probe />
          </DeferredConversationsProvider>
        </QueryClientProvider>
      </ApiProvider>,
    );

    // Renders synchronously without blocking on the lazy controller chunk.
    expect(screen.getByTestId('space')).toHaveTextContent('none');

    act(() => {
      capturedSetSpace('space-42');
    });
    expect(screen.getByTestId('space')).toHaveTextContent('space-42');
    expect(conversationUiStore.getState().selectedSpaceId).toBe('space-42');

    // Async calls invoked immediately transparently wait for the lazy bridge
    // and execute against the real controller.
    const createdId = await capturedCreate('Hello');
    expect(createdId).toBe('conv-1');
    await waitFor(() => expect(screen.getByTestId('loading')).toHaveTextContent('false'));
  });
});
