import { QueryClient } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { useStagedFilesStore } from '@/features/chat/stores/stagedFilesStore';
import { LOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useLoadedModels';
import type { ApiClient } from '@/lib/api';
import type { ChatResponse, ChatStreamEventDto, MessageDto, SourceDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { conversationDraftKey, readDraft, setDraft, useDraftStore } from '@/shared/drafts/drafts';
import type { Conversation, ConversationMessage, OptimisticMessage } from '@/types/conversation';

import { createConversationLifecycleRegistry } from './lifecycleRegistry';
import {
  adoptTurnResponse,
  applyTurnStreamPayload,
  beginOptimisticTurn,
  clearInFlightTurnState,
  findLastMessageByRole,
  reconcileCancelledTurn,
  reconcileFailedTurn,
  type StreamEventState,
} from './turnLifecycleHelpers';

const CHAT = 'chat-1';
const OTHER_CHAT = 'chat-2';
const CREATED = 'created-chat';
const REQUEST = 'request-1';
const USER_TEMP = 'user-temp';
const ASSISTANT_TEMP = 'assistant-temp';
const QUESTION = 'Where do tomatoes go?';
const AT = '2026-12-01T00:00:00.000Z';

const question = (overrides: Partial<OptimisticMessage> = {}): OptimisticMessage => ({
  tempId: USER_TEMP, requestId: REQUEST, conversationId: CHAT, content: QUESTION,
  role: 'user', status: 'pending', createdAt: AT, ...overrides,
});

const placeholder = (): OptimisticMessage => ({
  tempId: ASSISTANT_TEMP, conversationId: CHAT, content: '', role: 'assistant', status: 'pending', createdAt: AT,
});

const saved = (
  id: string,
  role: 'user' | 'assistant',
  content: string,
  metadata: Record<string, unknown> | null = null
): MessageDto => ({
  id, conversationId: CHAT, role, content, tokens: 1, status: 'completed', createdAt: AT,
  metadata: metadata ? JSON.stringify(metadata) : null,
});

const savedQuestion = (requestId = REQUEST) => saved('saved-user', 'user', QUESTION, { requestId });

const source: SourceDto = {
  documentId: 'doc-1', chunkId: 'chunk-1', content: 'Tomatoes want full sun.', score: 0.9, path: null, position: null,
  fileName: 'Garden.md', filePath: '/notes/Garden.md', mimeType: 'text/markdown', category: 'Note',
  fileSizeBytes: 10, modifiedAt: '', citationId: 1,
};

const retrievalTrace = { searchedDocuments: 3, passages: 2, files: 1, webPages: 0, scope: 'vault' } as const;
const turnModel = { id: 'model-1', name: 'Model One', seesImages: false };

const apiReturning = (messages: MessageDto[] | Error) => {
  const getConversationMessages = vi.fn(() => Promise.resolve(messages instanceof Error
    ? { ok: false as const, error: messages.message }
    : { ok: true as const, data: { messages, total: messages.length } }));
  return { api: { getConversationMessages } as unknown as ApiClient, getConversationMessages };
};

const freshStreamState = (overrides: Partial<StreamEventState> = {}): StreamEventState => ({
  settled: false,
  awaitingCapture: false,
  awaitingVerification: false,
  readyCapture: null,
  readyVerification: null,
  verificationConversationId: CHAT,
  ...overrides,
});

const ui = () => conversationUiStore.getState();

let queryClient: QueryClient;

beforeEach(() => {
  queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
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
  useDraftStore.setState({ drafts: {} });
  useStagedFilesStore.setState({ byConversation: {}, importingByConversation: {} });
});

describe('findLastMessageByRole', () => {
  it('finds the latest message of each role and nothing for a role that never spoke', () => {
    const messages = [
      saved('u1', 'user', 'first'), saved('a1', 'assistant', 'one'),
      saved('u2', 'user', 'second'), saved('a2', 'assistant', 'two'),
    ] as ConversationMessage[];

    expect(findLastMessageByRole(messages, 'user')?.id).toBe('u2');
    expect(findLastMessageByRole(messages, 'assistant')?.id).toBe('a2');
    expect(findLastMessageByRole(messages.slice(0, 1), 'assistant')).toBeUndefined();
    expect(findLastMessageByRole([], 'user')).toBeUndefined();
  });
});

describe('beginOptimisticTurn', () => {
  const begin = (showUserBubble: boolean) => beginOptimisticTurn({
    preparedMessages: ui().optimisticMessages,
    requestConversationId: CHAT,
    requestId: REQUEST,
    showUserBubble,
    userTempId: USER_TEMP,
    userMessage: question(),
    assistantTempId: ASSISTANT_TEMP,
    assistantMessage: placeholder(),
  });

  it('shows the question and an empty answer and clears only its own conversation\'s live state', () => {
    const trace = { searchedDocuments: 1, passages: 1, files: 1, scope: 'vault' as const };
    conversationUiStore.setState({
      error: 'an older failure',
      liveRetrieval: new Map([[CHAT, trace], [OTHER_CHAT, trace]]),
      liveSteps: new Map([[CHAT, []], [OTHER_CHAT, []]]),
      liveModel: new Map([[CHAT, { id: 'm', name: 'M' }], [OTHER_CHAT, { id: 'm', name: 'M' }]]),
    });

    begin(true);

    expect([...ui().optimisticMessages.keys()]).toEqual([USER_TEMP, ASSISTANT_TEMP]);
    expect(ui().inFlightGenerations.get(CHAT)).toBe(REQUEST);
    expect(ui().error).toBeNull();
    expect([...ui().liveRetrieval.keys()]).toEqual([OTHER_CHAT]);
    expect([...ui().liveSteps.keys()]).toEqual([OTHER_CHAT]);
    expect([...ui().liveModel.keys()]).toEqual([OTHER_CHAT]);
  });

  it('adds no question bubble for a regenerate', () => {
    begin(false);
    expect([...ui().optimisticMessages.keys()]).toEqual([ASSISTANT_TEMP]);
  });
});

describe('clearInFlightTurnState, the finally path of every turn', () => {
  const clear = (lifecycleCancelled: boolean, showUserBubble = true) => clearInFlightTurnState({
    requestConversationId: CHAT,
    requestId: REQUEST,
    lifecycleCancelled,
    showUserBubble,
    userTempId: USER_TEMP,
    assistantTempId: ASSISTANT_TEMP,
  });
  const inFlight = (messages: OptimisticMessage[], requestId = REQUEST) => conversationUiStore.setState({
    inFlightGenerations: new Map([[CHAT, requestId], [OTHER_CHAT, 'other-request']]),
    optimisticMessages: new Map(messages.map(message => [message.tempId, message])),
    liveSteps: new Map([[CHAT, []], [OTHER_CHAT, []]]),
    liveRetrieval: new Map([[CHAT, retrievalTrace], [OTHER_CHAT, retrievalTrace]]),
    liveModel: new Map([[CHAT, turnModel], [OTHER_CHAT, turnModel]]),
  });

  it('leaves the store alone when a newer turn owns the conversation', () => {
    inFlight([question(), placeholder()], 'newer-request');
    const before = ui();

    clear(true);

    expect(ui()).toBe(before);
  });

  it('ends a finished turn without touching the messages it already settled', () => {
    const failed = question({ status: 'failed', error: 'provider down' });
    inFlight([failed]);

    clear(false);

    expect(ui().optimisticMessages.get(USER_TEMP)).toEqual(failed);
    expect([...ui().inFlightGenerations.keys()]).toEqual([OTHER_CHAT]);
    expect([...ui().liveSteps.keys()]).toEqual([OTHER_CHAT]);
    expect([...ui().liveRetrieval.keys()]).toEqual([OTHER_CHAT]);
    expect([...ui().liveModel.keys()]).toEqual([OTHER_CHAT]);
  });

  it('keeps an interrupted question as a failed prompt and drops the answer when the chat closed mid-turn', () => {
    inFlight([question(), placeholder()]);

    clear(true);

    expect([...ui().optimisticMessages.values()]).toEqual([question({
      status: 'failed',
      error: 'The chat closed before this message finished. Try again to resend it.',
    })]);
    expect(ui().inFlightGenerations.has(CHAT)).toBe(false);
  });

  it('drops both placeholders of an interrupted regenerate', () => {
    inFlight([placeholder()]);

    clear(true, false);

    expect(ui().optimisticMessages.size).toBe(0);
    expect(ui().inFlightGenerations.has(CHAT)).toBe(false);
  });
});

describe('applyTurnStreamPayload', () => {
  const event = (overrides: Partial<ChatStreamEventDto> = {}): ChatStreamEventDto => ({
    conversationId: CHAT, requestId: REQUEST, done: false, ...overrides,
  });
  const apply = (
    payload: ChatStreamEventDto,
    { streamState = freshStreamState(), ownsTurn = true }: { streamState?: StreamEventState; ownsTurn?: boolean } = {}
  ) => {
    const enqueuePart = vi.fn();
    const stopListening = vi.fn();
    applyTurnStreamPayload({
      payload, requestId: REQUEST, requestConversationId: CHAT, assistantTempId: ASSISTANT_TEMP,
      streamState, ownsTurn: () => ownsTurn, queryClient, enqueuePart, stopListening,
    });
    return { enqueuePart, stopListening, streamState };
  };
  const pendingAnswer = saved('answer-1', 'assistant', 'Full sun [1].', {
    capture: { pending: true }, verification: { enabled: true, pending: true },
  }) as ConversationMessage;
  const captured = event({ status: 'captured', captured: { messageId: 'answer-1', sources: [source] } });
  const verified = event({
    status: 'verification',
    verification: { messageId: 'answer-1', verification: { enabled: true, claimsEvaluated: 1 } },
  });
  const metadataOf = () => JSON.parse(
    queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT))?.[0]?.metadata ?? '{}'
  ) as Record<string, unknown>;

  beforeEach(() => {
    conversationUiStore.setState({ optimisticMessages: new Map([[ASSISTANT_TEMP, placeholder()]]) });
  });

  it('ignores another request\'s events, even on the same conversation', () => {
    const { enqueuePart } = apply(event({ requestId: 'another', content: 'not ours' }));
    expect(enqueuePart).not.toHaveBeenCalled();
  });

  it('ignores a late event once the turn is no longer its own and nothing is awaited', () => {
    const { enqueuePart, streamState } = apply({ ...captured, content: 'late' }, { ownsTurn: false });
    expect(enqueuePart).not.toHaveBeenCalled();
    expect(streamState.readyCapture).toBeNull();
  });

  it('queues text and references for the answer, and ignores other conversations and the done marker', () => {
    const reference = { written: '[s1]', kind: 'source', number: 1 };
    const { enqueuePart } = apply(event({ content: 'Full sun ' }));
    const second = apply(event({ reference }));
    const otherChat = apply(event({ conversationId: OTHER_CHAT, content: 'elsewhere' }));
    const done = apply(event({ done: true, content: 'trailing' }));
    const empty = apply(event({ content: '' }));

    expect(enqueuePart).toHaveBeenCalledWith({ type: 'text', text: 'Full sun ' });
    expect(second.enqueuePart).toHaveBeenCalledWith({ type: 'reference', reference });
    expect(otherChat.enqueuePart).not.toHaveBeenCalled();
    expect(done.enqueuePart).not.toHaveBeenCalled();
    expect(empty.enqueuePart).not.toHaveBeenCalled();
  });

  it('shows steps, retrieval and the pinned model live, and refreshes the loaded models', () => {
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    const step = { id: 's1', kind: 'search_documents', label: 'Searching', state: 'running', startedAtMs: 0 };

    const stepped = apply(event({ status: 'step', step } as Partial<ChatStreamEventDto>));
    apply(event({
      status: 'retrieval', retrieval: { searchedDocuments: 3, passages: 2, files: 1, webPages: 0, scope: 'vault' },
    }));
    apply(event({ model: { id: 'model-1', name: 'Model One', seesImages: false } }));

    expect(ui().liveSteps.get(CHAT)).toEqual([expect.objectContaining({ id: 's1', state: 'running' })]);
    expect(ui().liveRetrieval.get(CHAT)).toMatchObject({ searchedDocuments: 3, passages: 2 });
    expect(ui().liveModel.get(CHAT)).toMatchObject({ id: 'model-1', name: 'Model One' });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: LOADED_MODELS_QUERY_KEY });
    expect(stepped.enqueuePart).not.toHaveBeenCalled();
  });

  it('merges streamed pictures into the answer placeholder', () => {
    const picture = {
      id: 'a'.repeat(32), ref: 'img-1', fileName: `${'a'.repeat(32)}.jpg`, mime: 'image/jpeg', width: 640, height: 480,
      byteSize: 1000, caption: 'Plane trees', sourceUrl: 'https://commons.wikimedia.org/wiki/File:Canopy.jpg',
      sourceTitle: 'File:Canopy.jpg', origin: 'wikimedia_commons', license: 'CC BY-SA 4.0', attribution: 'A. Photographer',
    };
    apply(event({ images: [picture] } as Partial<ChatStreamEventDto>));
    expect(ui().optimisticMessages.get(ASSISTANT_TEMP)?.images?.map(image => image.ref)).toEqual(['img-1']);
  });

  it('keeps a capture and a check that land before the response for the response to apply', () => {
    const streamState = freshStreamState();
    expect(apply(captured, { streamState }).stopListening).not.toHaveBeenCalled();
    expect(apply(verified, { streamState }).stopListening).not.toHaveBeenCalled();

    expect(streamState.readyCapture).toEqual({ messageId: 'answer-1', sources: [source] });
    expect(streamState.readyVerification).toMatchObject({ messageId: 'answer-1' });
  });

  it('patches captured pages in after the turn settled and keeps listening for the pending check', () => {
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const streamState = freshStreamState({ settled: true, awaitingCapture: true, awaitingVerification: true });

    const { stopListening } = apply(captured, { streamState, ownsTurn: false });

    expect(metadataOf()).toMatchObject({ sources: [source], capture: { pending: false } });
    expect(streamState.awaitingCapture).toBe(false);
    expect(stopListening).not.toHaveBeenCalled();
  });

  it('patches captured pages in when they are all the settled turn awaits, then stops listening', () => {
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const streamState = freshStreamState({ settled: true, awaitingCapture: true });

    const { stopListening } = apply(captured, { streamState, ownsTurn: false });

    expect(metadataOf()).toMatchObject({ sources: [source], capture: { pending: false } });
    expect(streamState.awaitingCapture).toBe(false);
    expect(stopListening).toHaveBeenCalledTimes(1);
  });

  it('patches the check in after the turn settled and keeps listening for the pending captured pages', () => {
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const streamState = freshStreamState({ settled: true, awaitingCapture: true, awaitingVerification: true });

    const { stopListening } = apply(verified, { streamState, ownsTurn: false });

    expect(metadataOf()).toMatchObject({ verification: { enabled: true, claimsEvaluated: 1 } });
    expect(streamState.awaitingVerification).toBe(false);
    expect(streamState.awaitingCapture).toBe(true);
    expect(stopListening).not.toHaveBeenCalled();
  });

  it('patches the check in after the turn settled and stops listening once nothing is awaited', () => {
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const streamState = freshStreamState({ settled: true, awaitingVerification: true });

    const { stopListening } = apply(verified, { streamState, ownsTurn: false });

    expect(metadataOf()).toMatchObject({ verification: { enabled: true, claimsEvaluated: 1 } });
    expect(streamState.awaitingVerification).toBe(false);
    expect(stopListening).toHaveBeenCalledTimes(1);
  });

  it('patches captured and verification events addressed to a newly created conversation', () => {
    const createdAnswer = { ...pendingAnswer, conversationId: CREATED };
    queryClient.setQueryData(conversationKeys.messages(CREATED), [createdAnswer]);
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const streamState = freshStreamState({ settled: true, awaitingCapture: true, awaitingVerification: true });

    const afterCapture = apply(
      { ...captured, conversationId: CREATED },
      { streamState, ownsTurn: false }
    );
    expect(afterCapture.stopListening).not.toHaveBeenCalled();
    expect(streamState.awaitingCapture).toBe(false);
    expect(streamState.readyCapture).toEqual({ messageId: 'answer-1', sources: [source] });

    const afterVerify = apply(
      { ...verified, conversationId: CREATED },
      { streamState, ownsTurn: false }
    );
    expect(afterVerify.stopListening).toHaveBeenCalledTimes(1);
    expect(streamState.awaitingVerification).toBe(false);
    expect(streamState.readyVerification).toMatchObject({ messageId: 'answer-1' });

    const createdMeta = JSON.parse(
      queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CREATED))?.[0]?.metadata ?? '{}'
    ) as Record<string, unknown>;
    expect(createdMeta).toMatchObject({
      sources: [source],
      capture: { pending: false },
      verification: { enabled: true, claimsEvaluated: 1 },
    });
    // The original request conversation's cache must remain untouched.
    expect(metadataOf()).toEqual({
      capture: { pending: true },
      verification: { enabled: true, pending: true },
    });
  });

  it('passes verification turn and reply through to streamState and the cached message', () => {
    queryClient.setQueryData(conversationKeys.messages(CHAT), [pendingAnswer]);
    const turn = {
      model: turnModel,
      steps: [{
        id: 'v1', kind: 'verify' as const, label: 'Checking the answer', state: 'done' as const,
        startedAtMs: 0, durationMs: 42, links: [],
      }],
      timing: { totalMs: 100, routerMs: 0, retrievalMs: 20, generationMs: 38, verificationMs: 42, toolMs: 0 },
      tokens: { completion: 12, contextUsed: 256 },
      router: null,
    };
    const reply = [{ type: 'text' as const, text: 'Verified full sun.' }];
    const streamState = freshStreamState({ settled: true, awaitingVerification: true });

    const { stopListening } = apply(
      event({
        status: 'verification',
        verification: {
          messageId: 'answer-1',
          verification: { enabled: true, claimsEvaluated: 1 },
          turn,
          reply,
        },
      }),
      { streamState, ownsTurn: false }
    );

    expect(stopListening).toHaveBeenCalledTimes(1);
    expect(streamState.readyVerification).toEqual({
      messageId: 'answer-1',
      verification: { enabled: true, claimsEvaluated: 1 },
      turn,
      reply,
    });
    expect(metadataOf()).toMatchObject({
      verification: { enabled: true, claimsEvaluated: 1 },
      turn,
    });
    const patched = queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT))?.[0];
    expect(patched?.reply).toEqual(reply);
  });

  it('ignores schema-invalid model, step and retrieval payloads without corrupting live state', () => {
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');

    const invalidModel = apply(
      event({ model: { id: 'model-1', name: 'Model One', origin: 'bogus' } } as unknown as Partial<ChatStreamEventDto>)
    );
    const invalidStep = apply(
      event({
        status: 'step',
        step: { id: '', kind: 'unknown_kind', label: 'Bad', state: 'running', startedAtMs: -1 },
        content: 'must not stream',
      } as unknown as Partial<ChatStreamEventDto>)
    );
    const invalidRetrieval = apply(
      event({
        status: 'retrieval',
        retrieval: { searchedDocuments: -1, passages: 0, files: 0, scope: 'invalid' },
        content: 'must not stream',
      } as unknown as Partial<ChatStreamEventDto>)
    );

    expect(ui().liveModel.has(CHAT)).toBe(false);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: LOADED_MODELS_QUERY_KEY });
    expect(ui().liveSteps.has(CHAT)).toBe(false);
    expect(ui().liveRetrieval.has(CHAT)).toBe(false);
    expect(invalidModel.enqueuePart).not.toHaveBeenCalled();
    expect(invalidStep.enqueuePart).not.toHaveBeenCalled();
    expect(invalidRetrieval.enqueuePart).not.toHaveBeenCalled();
  });
});

describe('reconcileCancelledTurn', () => {
  const cancel = async (
    transcript: MessageDto[],
    { ownsTurn = (): boolean => true, ownsComposer = true, showUserBubble = true } = {}
  ) => {
    const { api } = apiReturning(transcript);
    const settle = vi.fn();
    await reconcileCancelledTurn({
      requestConversationId: CHAT, content: QUESTION, showUserBubble, api, queryClient,
      ownsTurn, ownsComposer: () => ownsComposer, settleOptimisticMessages: settle,
    });
    return settle;
  };

  beforeEach(() => {
    conversationUiStore.setState({
      error: 'stale',
      optimisticMessages: new Map([[USER_TEMP, question()], [ASSISTANT_TEMP, placeholder()]]),
    });
  });

  it('writes the saved transcript, settles the turn and hands an unsaved question back to the composer', async () => {
    const settle = await cancel([]);

    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toEqual([]);
    expect(settle).toHaveBeenCalledWith();
    expect(ui().composerDraft).toBe(QUESTION);
    expect(ui().error).toBeNull();
  });

  it('keeps text the composer already holds', async () => {
    conversationUiStore.setState({ composerDraft: 'something newer' });
    await cancel([]);
    expect(ui().composerDraft).toBe('something newer');
  });

  it('files an unsaved question under its own conversation\'s draft when the composer is elsewhere', async () => {
    await cancel([], { ownsComposer: false });

    expect(readDraft(conversationDraftKey(CHAT))).toBe(QUESTION);
    expect(ui().composerDraft).toBeNull();
    expect(ui().error).toBeNull();
  });

  it('never overwrites a draft typed while the stop settled', async () => {
    setDraft(conversationDraftKey(CHAT), 'typed meanwhile');
    await cancel([], { ownsComposer: false });
    expect(readDraft(conversationDraftKey(CHAT))).toBe('typed meanwhile');
  });

  it('leaves the composer alone and drops the optimistic copy when the question was saved', async () => {
    const settle = await cancel([savedQuestion()]);

    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(false);
    expect(settle).toHaveBeenCalledWith();
    expect(ui().composerDraft).toBeNull();
    expect(ui().error).toBeNull();
  });

  it('restores nothing for a regenerate, which shows no question bubble', async () => {
    await cancel([], { showUserBubble: false });
    expect(ui().composerDraft).toBeNull();
  });

  it('does nothing once the turn is no longer its own', async () => {
    const settle = await cancel([savedQuestion()], { ownsTurn: () => false });

    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toBeUndefined();
    expect(settle).not.toHaveBeenCalled();
    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(true);
    expect(ui().composerDraft).toBeNull();
    expect(ui().error).toBe('stale');
  });
});

describe('reconcileFailedTurn', () => {
  const fail = async (transcript: MessageDto[] | Error, ownsTurn = () => true) => {
    const { api } = apiReturning(transcript);
    const optimisticAtSettle: string[][] = [];
    const settle = vi.fn(() => { optimisticAtSettle.push([...ui().optimisticMessages.keys()]); });
    await reconcileFailedTurn({
      requestConversationId: CHAT, errorMessage: 'provider down', api, queryClient, ownsTurn,
      settleOptimisticMessages: settle,
    });
    return { settle, optimisticAtSettle };
  };

  beforeEach(() => {
    conversationUiStore.setState({
      optimisticMessages: new Map([[USER_TEMP, question()], [ASSISTANT_TEMP, placeholder()]]),
    });
  });

  it('settles with the error and the saved transcript, then drops the copy whose request was saved', async () => {
    const { settle, optimisticAtSettle } = await fail([savedQuestion()]);

    const transcript = queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT));
    expect(transcript?.map(message => message.id)).toEqual(['saved-user']);
    expect(settle).toHaveBeenCalledWith('provider down', transcript);
    expect(optimisticAtSettle).toEqual([[USER_TEMP, ASSISTANT_TEMP]]);
    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(false);
  });

  it('keeps an unsaved prompt whose request the transcript does not hold', async () => {
    await fail([savedQuestion('older-request')]);
    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(true);
  });

  it('keeps the prompt and settles without a transcript when the transcript cannot be read', async () => {
    const { settle } = await fail(new Error('database locked'));

    expect(settle).toHaveBeenCalledWith('provider down', undefined);
    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toBeUndefined();
    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(true);
  });

  it('ignores a transcript read after the turn stopped being its own', async () => {
    const { settle } = await fail([savedQuestion()], () => false);

    expect(settle).toHaveBeenCalledWith('provider down', undefined);
    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toBeUndefined();
    expect(ui().optimisticMessages.has(USER_TEMP)).toBe(true);
  });
});

describe('adoptTurnResponse', () => {
  const response = (conversationId: string | undefined, messages: MessageDto[], sources: unknown[] = []) => ({
    conversationId, message: '', messages, contextUsed: 0, sources, timingMetrics: null,
  }) as unknown as ChatResponse;
  const answer = (metadata: Record<string, unknown> | null = null) => saved('answer-1', 'assistant', 'Full sun [1].', metadata);

  const adopt = (data: ChatResponse, overrides: Partial<Parameters<typeof adoptTurnResponse>[0]> = {}) => {
    const lifecycle = createConversationLifecycleRegistry();
    const settle = vi.fn();
    const addRequestedId = vi.fn();
    const streamState = freshStreamState();
    const params = {
      data, requestConversationId: CHAT, userTempId: USER_TEMP, assistantTempId: ASSISTANT_TEMP,
      streamState, lifecycle, cancelLifecycle: vi.fn(), replaceLifecycleRegistration: vi.fn(), queryClient,
      invalidateLists: vi.fn(() => Promise.resolve()), addRequestedId, settleOptimisticMessages: settle,
      ...overrides,
    };
    return { adopted: adoptTurnResponse(params), params };
  };
  const listParams = { spaceId: null, filterMode: 'all' as const, searchQuery: '' };
  const list = () => queryClient.getQueryData<Conversation[]>(conversationKeys.list(listParams));

  beforeEach(() => {
    conversationUiStore.setState({
      optimisticMessages: new Map([[USER_TEMP, question()], [ASSISTANT_TEMP, placeholder()]]),
    });
    queryClient.setQueryData<Conversation[]>(conversationKeys.list(listParams), [
      { id: CHAT, title: 'Garden', updatedAt: AT },
    ]);
  });

  it('fails the turn without moving anything when the response names no conversation', async () => {
    const register = vi.fn();
    const { adopted, params } = adopt(response(undefined, [answer()]), {
      lifecycle: { ...createConversationLifecycleRegistry(), register },
    });

    await expect(adopted).resolves.toBe(false);
    expect(params.settleOptimisticMessages)
      .toHaveBeenCalledWith('Chat response missing conversation ID. Please try again.');
    expect(params.streamState.verificationConversationId).toBe(CHAT);
    expect(register).not.toHaveBeenCalled();
    expect(params.replaceLifecycleRegistration).not.toHaveBeenCalled();
    expect(queryClient.getQueryData(conversationKeys.messages(CHAT))).toBeUndefined();
    expect(ui().optimisticMessages.size).toBe(2);
  });

  it('adopts an answer in its own conversation without moving its registration or the open chat', async () => {
    conversationUiStore.setState({ activeConversationId: OTHER_CHAT });
    const register = vi.fn();
    const { adopted, params } = adopt(response(CHAT, [saved('u', 'user', QUESTION), answer()]), {
      lifecycle: { ...createConversationLifecycleRegistry(), register },
    });

    await expect(adopted).resolves.toBe(true);
    expect(register).not.toHaveBeenCalled();
    expect(params.replaceLifecycleRegistration).not.toHaveBeenCalled();
    expect(queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT))?.map(m => m.id))
      .toEqual(['u', 'answer-1']);
    expect(ui().optimisticMessages.size).toBe(0);
    expect(ui().activeConversationId).toBe(OTHER_CHAT);
    expect(list()?.[0]?.updatedAt).not.toBe(AT);
    expect(params.addRequestedId).toHaveBeenCalledWith('requestedLinkedConversationIds', CHAT);
    expect(params.invalidateLists).toHaveBeenCalledTimes(1);
    expect(params.streamState).toMatchObject({ settled: true, awaitingCapture: false, awaitingVerification: false });
  });

  it('leaves a filtered list alone when its own conversation is not in it', async () => {
    queryClient.setQueryData<Conversation[]>(conversationKeys.list(listParams), []);
    await adopt(response(CHAT, [answer()])).adopted;
    expect(list()).toEqual([]);
  });

  it('moves the turn to a conversation it created before awaiting anything', async () => {
    const lifecycle = createConversationLifecycleRegistry();
    const cancelLifecycle = vi.fn();
    // The hook's own bookkeeping: release the old registration, keep the new.
    let unregister = lifecycle.register(CHAT, cancelLifecycle);
    const replaceLifecycleRegistration = vi.fn((next: () => void) => { unregister(); unregister = next; });
    let finishLists: () => void = () => {};
    const invalidateLists = vi.fn(() => new Promise<void>(resolve => { finishLists = resolve; }));
    useStagedFilesStore.getState().add(CHAT, ['/notes/plan.md']);

    const { adopted, params } = adopt(response(CREATED, [answer()]), {
      lifecycle, cancelLifecycle, replaceLifecycleRegistration, invalidateLists,
    });

    // Still awaiting the list refresh: the created conversation already owns the turn.
    expect(replaceLifecycleRegistration).toHaveBeenCalledTimes(1);
    lifecycle.cleanupConversation(CHAT);
    expect(cancelLifecycle).not.toHaveBeenCalled();
    expect(params.streamState.verificationConversationId).toBe(CREATED);
    expect(useStagedFilesStore.getState().byConversation[CREATED]?.map(file => file.path)).toEqual(['/notes/plan.md']);
    expect(useStagedFilesStore.getState().byConversation[CHAT]).toBeUndefined();
    expect(ui().activeConversationId).toBe(CREATED);
    expect(list()?.map(item => item.id)).toEqual([CREATED, CHAT]);
    expect(queryClient.getQueryData(conversationKeys.messages(CREATED))).toHaveLength(1);

    finishLists();
    await expect(adopted).resolves.toBe(true);
    lifecycle.cleanupConversation(CREATED);
    expect(cancelLifecycle).toHaveBeenCalledTimes(1);
  });

  it('hands back the created conversation\'s registration, so stopping the listener releases it', async () => {
    const lifecycle = createConversationLifecycleRegistry();
    const cancelLifecycle = vi.fn();
    let unregister = lifecycle.register(CHAT, cancelLifecycle);
    const { adopted } = adopt(response(CREATED, [answer()]), {
      lifecycle,
      cancelLifecycle,
      replaceLifecycleRegistration: next => { unregister(); unregister = next; },
    });
    await adopted;

    unregister();
    lifecycle.cleanupConversation(CREATED);
    lifecycle.cleanupConversation(CHAT);
    expect(cancelLifecycle).not.toHaveBeenCalled();
  });

  it('applies a capture and a check that landed first, and waits only for what is still pending', async () => {
    const pending = answer({ capture: { pending: true }, verification: { enabled: true, pending: true } });
    const capturedFirst = freshStreamState({ readyCapture: { messageId: 'answer-1', sources: [source] } });
    await adopt(response(CHAT, [pending]), { streamState: capturedFirst }).adopted;

    expect(capturedFirst).toMatchObject({ settled: true, awaitingCapture: false, awaitingVerification: true });
    const metadata = JSON.parse(
      queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT))?.[0]?.metadata ?? '{}'
    ) as Record<string, unknown>;
    expect(metadata).toMatchObject({ sources: [source], capture: { pending: false } });

    const checkedFirst = freshStreamState({
      readyVerification: { messageId: 'answer-1', verification: { enabled: true, claimsEvaluated: 2 } },
    });
    await adopt(response(CHAT, [pending]), { streamState: checkedFirst }).adopted;
    expect(checkedFirst).toMatchObject({ awaitingCapture: true, awaitingVerification: false });
    const checked = JSON.parse(
      queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT))?.[0]?.metadata ?? '{}'
    ) as Record<string, unknown>;
    expect(checked).toMatchObject({ capture: { pending: true } });
    expect(checked.verification).toEqual({ enabled: true, claimsEvaluated: 2 });
  });

  it('gives the response\'s sources to an answer saved without them', async () => {
    await adopt(response(CHAT, [answer()], [source])).adopted;
    const [stored] = queryClient.getQueryData<ConversationMessage[]>(conversationKeys.messages(CHAT)) ?? [];
    expect(stored?.sources?.map(item => item.chunkId)).toEqual(['chunk-1']);
  });
});
