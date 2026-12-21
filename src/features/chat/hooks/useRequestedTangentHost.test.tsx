import type { ReactNode } from 'react';

import { act, renderHook, waitFor } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import type { ConversationDto, GetConversationResponseDto } from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';

import { useRequestedTangentHost, type RequestedTangentHostThreads } from './useRequestedTangentHost';

function makeConversation(overrides: Partial<ConversationDto>): ConversationDto {
  return {
    id: 'parent-1',
    title: 'Parent thread',
    modelChoice: { kind: 'default' },
    systemPrompt: null,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    messageCount: 2,
    totalTokens: 0,
    spaceId: null,
    isSaved: false,
    isBookmarked: false,
    isPinned: false,
    isArchived: false,
    savedAt: null,
    bookmarkedAt: null,
    pinnedAt: null,
    archivedAt: null,
    lastMessagePreview: null,
    compaction: null,
    forkedFromConversationId: null,
    forkedFromMessageId: null,
    explorerRoot: null,
    reviewId: null,
    programId: null,
    lessonId: null,
    tangentParentId: null,
    ...overrides,
  };
}

function setup(options: {
  threads: RequestedTangentHostThreads;
  onOpenChat?: () => void;
  api?: Partial<ApiClient>;
}) {
  const backend = createTestApi(options.api ?? {});
  let location = '';
  const Probe = () => {
    const here = useLocation();
    location = here.pathname + here.search;
    return null;
  };
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={backend}>
      <MemoryRouter initialEntries={['/explorer']}>
        {children}
        <Probe />
      </MemoryRouter>
    </ApiProvider>
  );
  const initialProps: { threads: RequestedTangentHostThreads; onOpenChat?: () => void } = {
    threads: options.threads,
    onOpenChat: options.onOpenChat,
  };
  const hook = renderHook(
    (props: { threads: RequestedTangentHostThreads; onOpenChat?: () => void }) => useRequestedTangentHost(props),
    { wrapper, initialProps },
  );
  return { ...hook, location: () => location };
}

beforeEach(() => {
  conversationUiStore.setState({ requestedTangent: null });
  useToastStore.setState({ toasts: [] });
});

describe('useRequestedTangentHost', () => {
  it('selects an inactive local parent thread without clearing requestedTangent prematurely', () => {
    const select = vi.fn();
    const onOpenChat = vi.fn();
    setup({
      threads: { threads: [{ id: 't-a' }, { id: 't-b' }], activeId: 't-a', preparing: false, select },
      onOpenChat,
    });

    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 't-b', tangentId: 'tan-1' } }));

    expect(onOpenChat).toHaveBeenCalledTimes(1);
    expect(select).toHaveBeenCalledWith('t-b');
    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 't-b', tangentId: 'tan-1' });
  });

  it('waits while threads are still preparing before treating a tangent as cross-surface', () => {
    const getConversation = vi.fn();
    const select = vi.fn();
    const { rerender } = setup({
      threads: { threads: [], activeId: null, preparing: true, select },
      api: { getConversation },
    });

    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 't-b', tangentId: 'tan-1' } }));
    expect(getConversation).not.toHaveBeenCalled();
    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 't-b', tangentId: 'tan-1' });

    rerender({
      threads: { threads: [{ id: 't-b' }], activeId: null, preparing: false, select },
    });
    expect(select).toHaveBeenCalledWith('t-b');
    expect(getConversation).not.toHaveBeenCalled();
  });

  it('clears cross-surface requestedTangent and jumps to the owning review using GetConversationResponseDto', async () => {
    const response: GetConversationResponseDto = {
      conversation: makeConversation({ id: 'rev-thread', reviewId: 'rev-9', explorerRoot: '/repo/app' }),
    };
    const getConversation = vi.fn().mockResolvedValue({ ok: true, data: response });
    const { location } = setup({
      threads: { threads: [{ id: 'local-1' }], activeId: 'local-1', preparing: false, select: vi.fn() },
      api: { getConversation },
    });

    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'rev-thread', tangentId: 'tan-9' } }));

    expect(conversationUiStore.getState().requestedTangent).toBeNull();
    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(1));
    const [notice] = useToastStore.getState().toasts;
    expect(notice?.title).toBe('This tangent belongs to a review');
    expect(notice?.action?.label).toBe('Open review');

    act(() => notice?.action?.onClick());
    expect(location()).toBe('/review?review=rev-9');
    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 'rev-thread', tangentId: 'tan-9', handedOff: true });
  });

  it('jumps to the course a tutor chat belongs to, since Chat does not show it', async () => {
    const response: GetConversationResponseDto = {
      conversation: makeConversation({ id: 'tutor-thread', programId: 'course-3' }),
    };
    const { location } = setup({
      threads: { threads: [], activeId: null, preparing: false, select: vi.fn() },
      api: { getConversation: vi.fn().mockResolvedValue({ ok: true, data: response }) },
    });

    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'tutor-thread', tangentId: 'tan-3' } }));
    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(1));
    const [notice] = useToastStore.getState().toasts;
    act(() => notice?.action?.onClick());

    expect(location()).toBe('/studio?course=course-3&tab=tutor');
    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 'tutor-thread', tangentId: 'tan-3', handedOff: true });
  });

  it('keeps a tangent handed to this surface until its own threads arrive', () => {
    // The page was just navigated to, so it still shows no folder's threads, or another's.
    const getConversation = vi.fn();
    const select = vi.fn();
    const handedOff = { parentId: 't-b', tangentId: 'tan-1', handedOff: true } as const;
    conversationUiStore.setState({ requestedTangent: handedOff });
    const { rerender } = setup({
      threads: { threads: [{ id: 'other-folder' }], activeId: null, preparing: false, select },
      api: { getConversation },
    });
    expect(conversationUiStore.getState().requestedTangent).toEqual(handedOff);
    expect(getConversation).not.toHaveBeenCalled();

    rerender({ threads: { threads: [{ id: 't-b' }], activeId: null, preparing: false, select } });
    expect(select).toHaveBeenCalledWith('t-b');
  });
});
