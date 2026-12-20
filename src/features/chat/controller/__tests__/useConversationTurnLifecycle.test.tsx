import { QueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { VaultAPI } from '@/lib/api';
import type { MessageDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { ConversationMessage } from '@/types/conversation';

import { createConversationLifecycleRegistry } from '../lifecycleRegistry';
import { VERIFICATION_WAIT_MS } from '../messageMetadata';
import { useConversationTurnLifecycle } from '../useConversationTurnLifecycle';

/**
 * The finally path of a turn, which stayed in the hook when its steps moved
 * to turnLifecycleHelpers: it reads the stream state the helpers write to
 * decide whether to keep listening for the answer's check, and on which
 * conversation to mark that check interrupted when it never reports.
 */

const api = VaultAPI as unknown as Record<string, ReturnType<typeof vi.fn>>;

const CHAT = 'chat-1';
const CREATED = 'created-chat';

const pendingAnswer = (conversationId: string): MessageDto => ({
  id: 'answer-1', conversationId, role: 'assistant', content: 'Full sun [1].', tokens: 3,
  status: 'completed', createdAt: '2026-12-01T00:00:00.000Z',
  metadata: JSON.stringify({ verification: { enabled: true, pending: true } }),
});

const answered = (conversationId: string) => ({
  ok: true,
  data: {
    conversationId, message: 'Full sun [1].', messages: [pendingAnswer(conversationId)],
    contextUsed: 0, sources: [], timingMetrics: null,
  },
});

let queryClient: QueryClient;
let lifecycle: ReturnType<typeof createConversationLifecycleRegistry>;
let unlisten: ReturnType<typeof vi.fn<() => void>>;

const render = () => renderHook(() => useConversationTurnLifecycle({
  queryClient,
  conversations: [],
  invalidateLists: () => Promise.resolve(),
  lifecycle,
  addRequestedId: vi.fn(),
})).result;

const verificationOf = (conversationId: string) => {
  const [message] = queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(conversationId)) ?? [];
  return (JSON.parse(message?.metadata ?? '{}') as { verification?: unknown }).verification;
};

describe('useConversationTurnLifecycle finally path', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    // No component observes the transcript here, and the check's wait is as
    // long as the default cache lifetime: keep the cache for the wait.
    queryClient = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity } } });
    lifecycle = createConversationLifecycleRegistry();
    unlisten = vi.fn<() => void>();
    vi.mocked(listen).mockImplementationOnce(() => Promise.resolve(unlisten));
    api.getConversationMessages = vi.fn().mockResolvedValue({ ok: true, data: { messages: [], total: 0 } });
    conversationUiStore.setState({
      activeConversationId: CHAT,
      inFlightGenerations: new Map(),
      optimisticMessages: new Map(),
      liveRetrieval: new Map(),
      liveSteps: new Map(),
      liveModel: new Map(),
      composerDraft: null,
      error: null,
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('marks a check that never reports as interrupted once the wait runs out, then stops listening', async () => {
    api.chatWithConversation = vi.fn().mockResolvedValue(answered(CHAT));
    const result = render();

    await act(async () => { await result.current.sendMessage('Where do tomatoes go?', CHAT); });

    expect(conversationUiStore.getState().inFlightGenerations.size).toBe(0);
    expect(verificationOf(CHAT)).toEqual({ enabled: true, pending: true });
    expect(unlisten).not.toHaveBeenCalled();

    act(() => { vi.advanceTimersByTime(VERIFICATION_WAIT_MS); });

    expect(verificationOf(CHAT)).toEqual({ enabled: true, pending: false, interrupted: true });
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it('waits for the check on the conversation the turn created', async () => {
    api.chatWithConversation = vi.fn().mockResolvedValue(answered(CREATED));
    const result = render();

    await act(async () => { await result.current.sendMessage('Where do tomatoes go?', CHAT); });
    // The turn's registration moved with it: closing the requested id no longer reaches it.
    lifecycle.cleanupConversation(CHAT);
    expect(unlisten).not.toHaveBeenCalled();

    act(() => { vi.advanceTimersByTime(VERIFICATION_WAIT_MS); });

    expect(verificationOf(CREATED)).toEqual({ enabled: true, pending: false, interrupted: true });
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it('stops waiting for the check when the created conversation is closed', async () => {
    api.chatWithConversation = vi.fn().mockResolvedValue(answered(CREATED));
    const result = render();
    await act(async () => { await result.current.sendMessage('Where do tomatoes go?', CHAT); });

    lifecycle.cleanupConversation(CREATED);
    expect(unlisten).toHaveBeenCalledTimes(1);

    act(() => { vi.advanceTimersByTime(VERIFICATION_WAIT_MS); });
    expect(verificationOf(CREATED)).toEqual({ enabled: true, pending: true });
  });

  it('keeps the question as a failed prompt and rereads the transcript when the chat closes mid-turn', async () => {
    let finish: (value: unknown) => void = () => {};
    api.chatWithConversation = vi.fn(() => new Promise(resolve => { finish = resolve; }));
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    const result = render();

    let outcome: Promise<unknown> = Promise.resolve();
    await act(async () => { outcome = result.current.sendMessage('Where do tomatoes go?', CHAT); await Promise.resolve(); });
    await vi.waitFor(() => expect(api.chatWithConversation).toHaveBeenCalled());
    lifecycle.cleanupConversation(CHAT);
    await act(async () => { finish(answered(CHAT)); await outcome; });

    await expect(outcome).resolves.toBe('cancelled');
    const state = conversationUiStore.getState();
    expect(state.inFlightGenerations.size).toBe(0);
    expect([...state.optimisticMessages.values()]).toEqual([expect.objectContaining({
      role: 'user',
      status: 'failed',
      error: 'The chat closed before this message finished. Try again to resend it.',
    })]);
    expect(unlisten).toHaveBeenCalledTimes(1);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: conversationKeys.messages(CHAT) });
    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toBeUndefined();
  });

  it('settles a request that throws as a failed prompt and still ends the turn', async () => {
    api.chatWithConversation = vi.fn().mockRejectedValue(new Error('the backend went away'));
    const result = render();

    let outcome: unknown;
    await act(async () => { outcome = await result.current.sendMessage('Where do tomatoes go?', CHAT); });

    expect(outcome).toBe('failed');
    const state = conversationUiStore.getState();
    expect(state.inFlightGenerations.size).toBe(0);
    expect(state.error).toBe('the backend went away');
    expect([...state.optimisticMessages.values()]).toEqual([expect.objectContaining({
      role: 'user', status: 'failed', error: 'the backend went away',
    })]);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
