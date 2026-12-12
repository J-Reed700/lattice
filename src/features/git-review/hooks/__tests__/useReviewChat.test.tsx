import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';
import { deferred } from '@/tests/deferred';

import { failed, ok, reviewFixture } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { useReviewChat } from '../useReviewChat';

import type { ReviewThreads } from '../useReviewThread';

const mocks = vi.hoisted(() => ({ store: { sendMessage: vi.fn() } }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: typeof mocks.store) => unknown) => select(mocks.store),
}));

const HANDOFF = { text: '# Review comments on main…feat\n\n## src/a.rs\n- must fix: overflow\n', commentIds: ['k1', 'k2'] };
const initialView = useReviewViewStore.getInitialState();

let client: QueryClient;
let api: ApiClient;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

function threadsOf(overrides: Partial<ReviewThreads> = {}): ReviewThreads {
  return {
    threads: [],
    activeId: 'c1',
    preparing: false,
    error: null,
    select: vi.fn(),
    create: vi.fn(),
    remove: vi.fn(),
    retry: vi.fn(),
    ensureActive: vi.fn().mockResolvedValue('c1'),
    ...overrides,
  };
}

const backend = {
  gitReviewComposeHandoff: vi.fn(),
  gitReviewMarkSent: vi.fn(),
  gitReviewComposeAiPass: vi.fn(),
};

function renderChat(threads = threadsOf()) {
  return renderHook(() => useReviewChat({ review: reviewFixture(), filter: EMPTY_FILTER, threads }), { wrapper });
}

/** What the chat holds once the backend has saved a user message in the conversation. */
const saveUserMessage = (content: string, overrides: Record<string, unknown> = {}) =>
  act(() => {
    client.setQueryData(conversationKeys.messages('c1'), [
      { id: 'm1', conversationId: 'c1', role: 'user', content, status: 'completed', createdAt: new Date(Date.now() + 1000).toISOString(), ...overrides },
    ]);
  });

beforeEach(() => {
  vi.resetAllMocks();
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  api = createTestApi(backend);
  backend.gitReviewComposeHandoff.mockResolvedValue(ok(HANDOFF));
  backend.gitReviewMarkSent.mockResolvedValue(ok(null));
  backend.gitReviewComposeAiPass.mockResolvedValue(ok('Review the 3 files shown…'));
  mocks.store.sendMessage.mockResolvedValue('answered');
  useReviewViewStore.setState(initialView, true);
  useToastStore.setState({ toasts: [] });
  conversationUiStore.setState({ inFlightGenerations: new Map() });
  setDraft(conversationDraftKey('c1'), '');
});

describe('sending the comments to the chat', () => {
  it('puts the text in the composer of the review\'s thread, opens the chat and asks for the cursor', async () => {
    useReviewViewStore.setState({ chatOpen: false });
    const { result } = renderChat();
    expect(result.current.focusRequest).toBe(0);
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(backend.gitReviewComposeHandoff).toHaveBeenCalledWith('r1', 'unsent');
    expect(readDraft(conversationDraftKey('c1'))).toBe(HANDOFF.text);
    expect(useReviewViewStore.getState().chatOpen).toBe(true);
    expect(result.current.focusRequest).toBe(1);
  });

  it('marks nothing sent while the text only sits in the composer', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(backend.gitReviewMarkSent).not.toHaveBeenCalled();
  });

  it('marks the comments sent once the saved message that carries them is there, and only once', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    saveUserMessage(HANDOFF.text);
    await waitFor(() => expect(backend.gitReviewMarkSent).toHaveBeenCalledWith(['k1', 'k2']));
    saveUserMessage(HANDOFF.text, { id: 'm2' });
    expect(backend.gitReviewMarkSent).toHaveBeenCalledTimes(1);
  });

  it('marks them when the reader edited the text before sending', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    saveUserMessage(`Take the first one only.\n\n${HANDOFF.text}`);
    await waitFor(() => expect(backend.gitReviewMarkSent).toHaveBeenCalledTimes(1));
  });

  it('does not mark them for a message that failed, nor for one about something else', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    saveUserMessage(HANDOFF.text, { status: 'failed' });
    saveUserMessage('What does the parser do?', { id: 'm3' });
    expect(backend.gitReviewMarkSent).not.toHaveBeenCalled();
    saveUserMessage(HANDOFF.text, { id: 'm4' });
    await waitFor(() => expect(backend.gitReviewMarkSent).toHaveBeenCalledTimes(1));
  });

  it('waits for the chat to take the message: one still being answered is not sent yet, and one the model could not answer never was', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    saveUserMessage(HANDOFF.text, { status: 'pending' });
    expect(backend.gitReviewMarkSent).not.toHaveBeenCalled();
    saveUserMessage(HANDOFF.text, { status: 'failed' });
    expect(backend.gitReviewMarkSent).not.toHaveBeenCalled();
    saveUserMessage(HANDOFF.text, { status: 'completed' });
    await waitFor(() => expect(backend.gitReviewMarkSent).toHaveBeenCalledWith(['k1', 'k2']));
  });

  it('marks the comments of every handoff the message carries, when a second was placed before the first went', async () => {
    const second = { text: '# Review comments on main…feat\n\n## src/b.rs\n- nit: rename\n', commentIds: ['k3'] };
    backend.gitReviewComposeHandoff.mockResolvedValueOnce(ok(HANDOFF)).mockResolvedValueOnce(ok(second));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(readDraft(conversationDraftKey('c1'))).toBe(`${HANDOFF.text.trim()}\n\n${second.text}`);
    saveUserMessage(readDraft(conversationDraftKey('c1')));
    await waitFor(() => expect(backend.gitReviewMarkSent).toHaveBeenCalledTimes(2));
    const marked = backend.gitReviewMarkSent.mock.calls.map(([ids]) => ids);
    expect(marked).toHaveLength(2);
    expect(marked).toEqual(expect.arrayContaining([['k1', 'k2'], ['k3']]));
  });

  it('says so when marking fails, and does not try again by itself', async () => {
    backend.gitReviewMarkSent.mockResolvedValue(failed('The database is locked.'));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    saveUserMessage(HANDOFF.text);
    await waitFor(() => expect(toasts()).toContainEqual({ title: "Couldn't mark the comments as sent", message: 'The database is locked.' }));
    expect(backend.gitReviewMarkSent).toHaveBeenCalledTimes(1);
  });

  it('keeps what the reader had already typed, with the comments after it', async () => {
    setDraft(conversationDraftKey('c1'), 'Start with the parser.');
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('all');
    });
    expect(backend.gitReviewComposeHandoff).toHaveBeenCalledWith('r1', 'all');
    expect(readDraft(conversationDraftKey('c1'))).toBe(`Start with the parser.\n\n${HANDOFF.text}`);
  });

  it('sends the comments named when asked for them', async () => {
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat({ comments: ['k2'] });
    });
    expect(backend.gitReviewComposeHandoff).toHaveBeenCalledWith('r1', { comments: ['k2'] });
  });

  it('makes a thread when the review has none to put it in', async () => {
    const threads = threadsOf({ activeId: null, ensureActive: vi.fn().mockResolvedValue('c1') });
    const { result } = renderChat(threads);
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(threads.ensureActive).toHaveBeenCalledTimes(1);
    expect(readDraft(conversationDraftKey('c1'))).toBe(HANDOFF.text);
  });

  it('says there is nothing to send when every comment has gone, and puts nothing in the composer', async () => {
    backend.gitReviewComposeHandoff.mockResolvedValue(ok({ text: '', commentIds: [] }));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(toasts()).toEqual([{ title: 'No comments to send', message: 'Every comment has already gone to a chat.' }]);
    expect(readDraft(conversationDraftKey('c1'))).toBe('');
    expect(result.current.focusRequest).toBe(0);
  });

  it('says what the backend said when it cannot compose the text', async () => {
    backend.gitReviewComposeHandoff.mockResolvedValue(failed('That review is gone.'));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(toasts()).toEqual([{ title: "Couldn't prepare the comments", message: 'That review is gone.' }]);
  });

  it('says so when no thread could be made, and leaves the composer alone', async () => {
    const { result } = renderChat(threadsOf({ activeId: null, ensureActive: vi.fn().mockResolvedValue(null) }));
    await act(async () => {
      await result.current.actions.sendToChat('unsent');
    });
    expect(toasts()).toEqual([{ title: "Couldn't open a chat for this review", message: undefined }]);
    expect(readDraft(conversationDraftKey('c1'))).toBe('');
  });

  it('reports itself busy while the text is being composed', async () => {
    const composed = deferred<ReturnType<typeof ok>>();
    backend.gitReviewComposeHandoff.mockReturnValue(composed.promise);
    const { result } = renderChat();
    expect(result.current.actions.busy).toBe(false);
    let sending!: Promise<void>;
    act(() => {
      sending = result.current.actions.sendToChat('unsent');
    });
    await waitFor(() => expect(result.current.actions.busy).toBe(true));
    await act(async () => {
      composed.resolve(ok(HANDOFF));
      await sending;
    });
    expect(result.current.actions.busy).toBe(false);
  });
});

describe('Review with AI', () => {
  it('composes the message for the filter in force and sends it in the review\'s thread', async () => {
    useReviewViewStore.setState({ chatOpen: false });
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(backend.gitReviewComposeAiPass).toHaveBeenCalledWith('r1', EMPTY_FILTER);
    expect(mocks.store.sendMessage).toHaveBeenCalledWith('Review the 3 files shown…', 'c1');
    expect(useReviewViewStore.getState().chatOpen).toBe(true);
  });

  it('leaves the chat as it was when the message could not be prepared', async () => {
    useReviewViewStore.setState({ chatOpen: false });
    backend.gitReviewComposeAiPass.mockResolvedValue(failed('The filter shows no files.'));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(useReviewViewStore.getState().chatOpen).toBe(false);
    expect(mocks.store.sendMessage).not.toHaveBeenCalled();
  });

  it('prepares one message when asked twice before the first is ready', async () => {
    const composed = deferred<ReturnType<typeof ok>>();
    backend.gitReviewComposeAiPass.mockReturnValue(composed.promise);
    const { result } = renderChat();
    let first!: Promise<void>;
    act(() => {
      first = result.current.actions.reviewWithAi();
    });
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    await act(async () => {
      composed.resolve(ok('Review the 3 files shown…'));
      await first;
    });
    expect(backend.gitReviewComposeAiPass).toHaveBeenCalledTimes(1);
    expect(mocks.store.sendMessage).toHaveBeenCalledTimes(1);
  });

  it('sends nothing, and says so, while the thread is still answering', async () => {
    conversationUiStore.setState({ inFlightGenerations: new Map([['c1', 'request-1']]) });
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(mocks.store.sendMessage).not.toHaveBeenCalled();
    expect(toasts()).toEqual([{ title: 'The chat is still answering', message: 'Ask for the review again when it has finished.' }]);
  });

  it('makes a thread first when the review has none', async () => {
    const threads = threadsOf({ activeId: null, ensureActive: vi.fn().mockResolvedValue('c9') });
    const { result } = renderChat(threads);
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(mocks.store.sendMessage).toHaveBeenCalledWith('Review the 3 files shown…', 'c9');
  });

  it('says what the backend said when it cannot compose the message, and sends nothing', async () => {
    backend.gitReviewComposeAiPass.mockResolvedValue(failed('That review is gone.'));
    const { result } = renderChat();
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(toasts()).toEqual([{ title: "Couldn't prepare the review", message: 'That review is gone.' }]);
    expect(mocks.store.sendMessage).not.toHaveBeenCalled();
  });

  it('sends nothing when no thread could be made', async () => {
    const { result } = renderChat(threadsOf({ activeId: null, ensureActive: vi.fn().mockResolvedValue(null) }));
    await act(async () => {
      await result.current.actions.reviewWithAi();
    });
    expect(mocks.store.sendMessage).not.toHaveBeenCalled();
    expect(toasts().map((toast) => toast.title)).toEqual(["Couldn't open a chat for this review"]);
  });
});

describe('asking the chat about lines', () => {
  it('focuses the column, picks the lines as the chip, opens the chat and asks for the cursor', () => {
    useReviewViewStore.setState({ chatOpen: false });
    const { result } = renderChat();
    act(() => result.current.actions.askChat({ path: 'src/a.rs', side: 'head', selection: { start: 11, count: 2 } }));
    expect(useReviewViewStore.getState()).toMatchObject({
      chatOpen: true,
      focusedPath: 'src/a.rs',
      selection: { path: 'src/a.rs', side: 'head', startLine: 11, lineCount: 2 },
    });
    expect(result.current.focusRequest).toBe(1);
  });

  it('clears the chip when no lines were picked', () => {
    useReviewViewStore.setState({ selection: { path: 'src/b.rs', side: 'base', startLine: 1, lineCount: 1 } });
    const { result } = renderChat();
    act(() => result.current.actions.askChat({ path: 'src/a.rs', side: 'head', selection: null }));
    expect(useReviewViewStore.getState()).toMatchObject({ focusedPath: 'src/a.rs', selection: null });
    expect(result.current.focusRequest).toBe(1);
  });

  it('asks for the cursor again each time', () => {
    const { result } = renderChat();
    act(() => result.current.actions.askChat({ path: 'a.rs', side: 'head', selection: null }));
    act(() => result.current.actions.askChat({ path: 'a.rs', side: 'head', selection: null }));
    expect(result.current.focusRequest).toBe(2);
  });
});
