import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';

import { registerCodeTangentSurface } from '../../model/surfaces';
import { codeTangentKeys, refreshCodeTangent, useAskCodeTangent, useCodeTangents, useCodeTangentSummaries } from '../queries';

const h = vi.hoisted(() => ({
  api: { listCodeTangents: vi.fn(), listCodeTangentSummaries: vi.fn(), createCodeTangent: vi.fn() },
  fetchConversationList: vi.fn(),
  sendMessage: vi.fn(),
}));
vi.mock('@/lib/api', () => ({ VaultAPI: h.api, default: h.api }));
vi.mock('@/features/chat', () => ({ fetchConversationList: h.fetchConversationList }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { sendMessage: unknown }) => unknown) => select({ sendMessage: h.sendMessage }),
}));

const ROOT = '/work/app';
const anchor = {
  root: ROOT,
  path: 'src/app.rs',
  startLine: 40,
  lineCount: 3,
  revision: null,
  excerpt: 'fn main() {\n    run();\n}\n',
  surface: 'explorer' as const,
};

const dto = (id: string, overrides: Partial<Wire.ConversationTangentDto> = {}): Wire.ConversationTangentDto => ({
  conversationId: id,
  parentConversationId: 'p1',
  sourceConversationId: 'p1',
  sourceMessageId: null,
  selectedText: anchor.excerpt,
  title: 'app.rs · lines 40–42',
  createdAt: '2026-12-12T10:00:00.000Z',
  updatedAt: '2026-12-12T10:00:00.000Z',
  contextMessageCount: 1,
  replyCount: 0,
  code: { ...anchor, reviewId: null },
  ...overrides,
});

const conversation = (id: string, overrides: Record<string, unknown> = {}) => ({
  id,
  explorerRoot: ROOT,
  reviewId: null,
  updatedAt: '2026-12-12T09:00:00.000Z',
  ...overrides,
});

/** The screens a test opened, closed again after it, so none is showing in the next. */
const open: Array<() => void> = [];
const showing = (threadId: string | null, root = ROOT, reviewId: string | null = null) => {
  open.push(registerCodeTangentSurface({ root, reviewId, threadId: () => threadId }));
};
afterEach(() => {
  for (const close of open.splice(0)) close();
});

let client: QueryClient;
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;

beforeEach(() => {
  vi.clearAllMocks();
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  h.fetchConversationList.mockResolvedValue([]);
  h.sendMessage.mockResolvedValue('answered');
});

describe('useCodeTangents', () => {
  it('lists the tangents on a file, as tangents on code', async () => {
    h.api.listCodeTangents.mockResolvedValue({ ok: true, data: [dto('t1'), dto('t2', { code: null, sourceMessageId: 'm1' })] });

    const { result } = renderHook(() => useCodeTangents(ROOT, 'src/app.rs'), { wrapper });

    await waitFor(() => expect(result.current.tangents.map((tangent) => tangent.id)).toEqual(['t1']));
    expect(h.api.listCodeTangents).toHaveBeenCalledWith(ROOT, 'src/app.rs');
    expect(result.current.isPending).toBe(false);
    expect(result.current.tangents[0]).toMatchObject({ parentId: 'p1', replies: 0, anchor: { startLine: 40, lineCount: 3 } });
  });

  it('is pending until the list arrives', async () => {
    h.api.listCodeTangents.mockResolvedValue({ ok: true, data: [] });

    const { result } = renderHook(() => useCodeTangents(ROOT, 'src/app.rs'), { wrapper });

    expect(result.current.isPending).toBe(true);
    await waitFor(() => expect(result.current.isPending).toBe(false));
  });

  it('reads nothing while there is no file', () => {
    const { result } = renderHook(() => useCodeTangents(ROOT, null), { wrapper });

    expect(result.current).toEqual({ tangents: [], isPending: false });
    expect(h.api.listCodeTangents).not.toHaveBeenCalled();
  });
});

describe('useCodeTangentSummaries', () => {
  it('lists how many tangents each file has, a row for each version of it, in one read', async () => {
    const rows = [
      { path: 'src/app.rs', revision: null, count: 2 },
      { path: 'src/app.rs', revision: 'abc1234', count: 1 },
      { path: 'src/lib.rs', revision: null, count: 3 },
    ];
    h.api.listCodeTangentSummaries.mockResolvedValue({ ok: true, data: rows });

    const { result } = renderHook(() => useCodeTangentSummaries(ROOT), { wrapper });

    expect(result.current.isPending).toBe(true);
    await waitFor(() => expect(result.current.summaries).toEqual(rows));
    expect(h.api.listCodeTangentSummaries).toHaveBeenCalledExactlyOnceWith(ROOT);
    expect(result.current.isPending).toBe(false);
  });

  it('reads nothing while there is no folder', () => {
    const { result } = renderHook(() => useCodeTangentSummaries(null), { wrapper });

    expect(result.current).toEqual({ summaries: [], isPending: false });
    expect(h.api.listCodeTangentSummaries).not.toHaveBeenCalled();
  });

  it('is refreshed with a file\'s list when a tangent\'s answers change it', () => {
    client.setQueryData(codeTangentKeys.summaries(ROOT), []);
    client.setQueryData(codeTangentKeys.summaries('/other'), []);

    refreshCodeTangent(client, { anchor: { ...anchor, reviewId: null }, parentId: 'p1' });

    expect(client.getQueryState(codeTangentKeys.summaries(ROOT))?.isInvalidated).toBe(true);
    expect(client.getQueryState(codeTangentKeys.summaries('/other'))?.isInvalidated).toBe(false);
  });
});

describe('useAskCodeTangent', () => {
  it('starts the tangent under the thread of the screen it is asked on, and asks the question there', async () => {
    showing('shown-thread');
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9', { parentConversationId: 'shown-thread' }) });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    let tangent: Awaited<ReturnType<typeof result.current.ask>> | undefined;
    await act(async () => {
      tangent = await result.current.ask(anchor, '  Why is this here?  ');
    });

    expect(h.api.createCodeTangent).toHaveBeenCalledWith({
      parentConversationId: 'shown-thread',
      anchor: { ...anchor, reviewId: null },
    });
    expect(tangent).toMatchObject({ id: 't9', parentId: 'shown-thread' });
    expect(h.sendMessage).toHaveBeenCalledExactlyOnceWith('Why is this here?', 't9');
  });

  it('asks nothing when no question comes with it', async () => {
    showing('shown-thread');
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask(anchor);
    });
    await act(async () => {
      await result.current.ask(anchor, '   ');
    });

    expect(h.sendMessage).not.toHaveBeenCalled();
  });

  it('puts the new tangent in the lists that show it, without waiting for them to be read again', async () => {
    showing('p1');
    client.setQueryData(conversationKeys.tangents('p1'), [dto('old')]);
    client.setQueryData(codeTangentKeys.file(ROOT, 'src/app.rs'), []);
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask(anchor);
    });

    expect(client.getQueryData<Wire.ConversationTangentDto[]>(conversationKeys.tangents('p1'))?.map((item) => item.conversationId)).toEqual(['t9', 'old']);
    expect(client.getQueryData<Array<{ id: string }>>(codeTangentKeys.file(ROOT, 'src/app.rs'))?.map((item) => item.id)).toEqual(['t9']);
  });

  it('refreshes the counts of the lists of files when a tangent is made', async () => {
    showing('p1');
    client.setQueryData(codeTangentKeys.summaries(ROOT), [{ path: 'src/app.rs', revision: null, count: 1 }]);
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask(anchor);
    });

    expect(client.getQueryState(codeTangentKeys.summaries(ROOT))?.isInvalidated).toBe(true);
  });

  it('leaves a list that was never read to be read, rather than showing only the new tangent', async () => {
    showing('p1');
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask(anchor);
    });

    expect(client.getQueryData(conversationKeys.tangents('p1'))).toBeUndefined();
    expect(client.getQueryData(codeTangentKeys.file(ROOT, 'src/app.rs'))).toBeUndefined();
  });

  it('falls back to the newest thread of the folder when no screen is showing it', async () => {
    h.fetchConversationList.mockResolvedValue([
      conversation('old-folder'),
      conversation('new-folder', { updatedAt: '2026-12-12T11:00:00.000Z' }),
      conversation('a-review-thread', { reviewId: 'r1', updatedAt: '2026-12-12T12:00:00.000Z' }),
      conversation('elsewhere', { explorerRoot: '/other', updatedAt: '2026-12-12T13:00:00.000Z' }),
    ]);
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask(anchor);
    });

    expect(h.api.createCodeTangent).toHaveBeenCalledWith(expect.objectContaining({ parentConversationId: 'new-folder' }));
  });

  it('falls back to the review\'s own thread for a tangent asked in a review', async () => {
    h.fetchConversationList.mockResolvedValue([
      conversation('folder-thread', { updatedAt: '2026-12-12T12:00:00.000Z' }),
      conversation('review-thread', { reviewId: 'r1' }),
    ]);
    h.api.createCodeTangent.mockResolvedValue({ ok: true, data: dto('t9') });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await result.current.ask({ ...anchor, surface: 'review', reviewId: 'r1', revision: 'abc1234' });
    });

    expect(h.api.createCodeTangent).toHaveBeenCalledWith({
      parentConversationId: 'review-thread',
      anchor: { ...anchor, surface: 'review', reviewId: 'r1', revision: 'abc1234' },
    });
  });

  it('says what to do when there is no thread to hang the tangent from, and makes nothing', async () => {
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await expect(result.current.ask(anchor, 'Why?')).rejects.toThrow('Open the chat beside this folder once, then ask again.');
    });
    await act(async () => {
      await expect(result.current.ask({ ...anchor, surface: 'review', reviewId: 'r1' }, 'Why?')).rejects.toThrow(
        'Open the chat beside this review once, then ask again.',
      );
    });

    expect(h.api.createCodeTangent).not.toHaveBeenCalled();
    expect(h.sendMessage).not.toHaveBeenCalled();
  });

  it('passes on the reason the backend refused, and asks nothing', async () => {
    showing('p1');
    h.api.createCodeTangent.mockResolvedValue({ ok: false, error: 'Select fewer lines for a tangent: 600 is more than the 500 it can hold.' });
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });

    await act(async () => {
      await expect(result.current.ask(anchor, 'Why?')).rejects.toThrow('Select fewer lines for a tangent');
    });

    expect(h.sendMessage).not.toHaveBeenCalled();
  });

  it('says it is asking while the tangent is being made', async () => {
    showing('p1');
    let finish!: (value: unknown) => void;
    h.api.createCodeTangent.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const { result } = renderHook(() => useAskCodeTangent(), { wrapper });
    expect(result.current.asking).toBe(false);

    let asked!: Promise<unknown>;
    act(() => {
      asked = result.current.ask(anchor);
    });
    await waitFor(() => expect(result.current.asking).toBe(true));

    await act(async () => {
      finish({ ok: true, data: dto('t9') });
      await asked;
    });
    await waitFor(() => expect(result.current.asking).toBe(false));
  });
});
