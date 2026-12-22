import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { createTestApi } from '@/tests/apiClient';

import { failed, ok } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import {
  useBindReviewConversation,
  useComposeAiPass,
  useComposeHandoff,
  useExportMarkdown,
  useMarkSent,
  useReferenceText,
} from '../chat';
import { discussionKeys } from '../discussions';
import { gitReviewKeys } from '../queries';

const OPTIONS: Wire.DiffOptionsDto = { whitespace: 'ignoreTrailing', eol: 'normalize' };

let client: QueryClient;
let api: ApiClient;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

const watchInvalidations = (queryClient: QueryClient) => vi.spyOn(queryClient, 'invalidateQueries');
let invalidated: ReturnType<typeof watchInvalidations>;
const invalidatedKeys = () => invalidated.mock.calls.map(([filters]) => filters?.queryKey);

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  invalidated = watchInvalidations(client);
  api = createTestApi({});
});

async function run<Variables>(
  result: { current: { mutateAsync: (variables: Variables) => Promise<unknown> } },
  variables: Variables,
) {
  await act(async () => {
    await result.current.mutateAsync(variables);
  });
}

const side = (text: string | null, overrides: Partial<Wire.FileSideDto> = {}): Wire.FileSideDto => ({
  text,
  binary: false,
  tooLarge: false,
  lossy: false,
  lfs: false,
  lineEnding: 'lf',
  lineCount: text === null ? 0 : text.split('\n').length,
  size: text?.length ?? 0,
  ...overrides,
});

describe('binding a conversation to a review', () => {
  it('files it under the review, and reads its record and the conversation lists again', async () => {
    const gitReviewBindConversation = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewBindConversation });
    const { result } = renderHook(() => useBindReviewConversation(), { wrapper });
    await run(result, { conversationId: 'c1', reviewId: 'r1' });
    expect(gitReviewBindConversation).toHaveBeenCalledWith('c1', 'r1');
    expect(invalidatedKeys()).toEqual([conversationKeys.detail('c1'), conversationKeys.lists]);
  });

  it('says what the backend said when it refuses, and invalidates nothing', async () => {
    api = createTestApi({ gitReviewBindConversation: vi.fn().mockResolvedValue(failed('That review is gone.')) });
    const { result } = renderHook(() => useBindReviewConversation(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ conversationId: 'c1', reviewId: 'r1' })).rejects.toThrow('That review is gone.');
    });
    expect(invalidatedKeys()).toEqual([]);
  });
});

describe('the texts that leave a review', () => {
  it('a handoff is composed for the scope asked, and marks nothing', async () => {
    const handoff: Wire.HandoffDto = { text: '# Review comments', commentIds: ['k1', 'k2'] };
    const gitReviewComposeHandoff = vi.fn().mockResolvedValue(ok(handoff));
    api = createTestApi({ gitReviewComposeHandoff });
    const { result } = renderHook(() => useComposeHandoff(), { wrapper });
    await act(async () => {
      expect(await result.current.mutateAsync({ reviewId: 'r1', scope: 'unsent' })).toEqual(handoff);
    });
    expect(gitReviewComposeHandoff).toHaveBeenCalledWith('r1', 'unsent');
    expect(invalidatedKeys()).toEqual([]);

    await run(result, { reviewId: 'r1', scope: { comments: ['k2'] } });
    expect(gitReviewComposeHandoff).toHaveBeenLastCalledWith('r1', { comments: ['k2'] });
  });

  it('the AI pass is composed for the filter in force', async () => {
    const gitReviewComposeAiPass = vi.fn().mockResolvedValue(ok('Review these 3 files…'));
    api = createTestApi({ gitReviewComposeAiPass });
    const filter = { ...EMPTY_FILTER, hideGenerated: true };
    const { result } = renderHook(() => useComposeAiPass(), { wrapper });
    await act(async () => {
      expect(await result.current.mutateAsync({ reviewId: 'r1', filter })).toBe('Review these 3 files…');
    });
    expect(gitReviewComposeAiPass).toHaveBeenCalledWith('r1', filter);
  });

  it('the Markdown is exported for the scope asked', async () => {
    const gitReviewExportMarkdown = vi.fn().mockResolvedValue(ok('# Fix the parser\n'));
    api = createTestApi({ gitReviewExportMarkdown });
    const { result } = renderHook(() => useExportMarkdown(), { wrapper });
    await act(async () => {
      expect(await result.current.mutateAsync({ reviewId: 'r1', scope: 'all' })).toBe('# Fix the parser\n');
    });
    expect(gitReviewExportMarkdown).toHaveBeenCalledWith('r1', 'all');
    expect(invalidatedKeys()).toEqual([]);
  });

  it('a refused composition says why', async () => {
    api = createTestApi({ gitReviewComposeHandoff: vi.fn().mockResolvedValue(failed('That review is gone.')) });
    const { result } = renderHook(() => useComposeHandoff(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', scope: 'unsent' })).rejects.toThrow('That review is gone.');
    });
  });
});

describe('marking comments sent (design §12.7)', () => {
  it('names the comments, then reads the discussions, the files’ counts, the review and the lists that count them again', async () => {
    const gitReviewMarkSent = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewMarkSent });
    const { result } = renderHook(() => useMarkSent(), { wrapper });
    await run(result, { reviewId: 'r1', commentIds: ['k1', 'k2'] });
    expect(gitReviewMarkSent).toHaveBeenCalledWith(['k1', 'k2']);
    expect(invalidatedKeys()).toEqual([
      discussionKeys.of('r1'),
      gitReviewKeys.filesOf('r1'),
      gitReviewKeys.review('r1'),
      gitReviewKeys.reviewLists,
    ]);
  });

  it('leaves the caches as they were when the backend refuses', async () => {
    api = createTestApi({ gitReviewMarkSent: vi.fn().mockResolvedValue(failed('No such comment.')) });
    const { result } = renderHook(() => useMarkSent(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', commentIds: ['k1'] })).rejects.toThrow('No such comment.');
    });
    expect(invalidatedKeys()).toEqual([]);
  });
});

describe("a read-only column's text", () => {
  const scope = { reviewId: 'r1', root: '/code/lattice', options: OPTIONS };

  it('is a side of an earlier round, from that round\'s diff', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(
      ok({ path: 'a.rs', base: side('old\n'), head: side('new\n'), diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } }),
    );
    const gitReviewFileAt = vi.fn();
    const explorerReadFile = vi.fn();
    api = createTestApi({ gitReviewFileDiff, gitReviewFileAt, explorerReadFile });
    const source = { kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'a.rs' } as const;
    const { result } = renderHook(() => useReferenceText(source, scope), { wrapper });
    expect(result.current).toEqual({ status: 'loading' });
    await waitFor(() => expect(result.current).toEqual({ status: 'ready', text: 'old\n', message: null }));
    expect(gitReviewFileDiff).toHaveBeenCalledWith('r1', 's1', 'a.rs', OPTIONS, false);
    expect(gitReviewFileAt).not.toHaveBeenCalled();
    expect(explorerReadFile).not.toHaveBeenCalled();
  });

  it('is the head side when the reference names it, and says so when that side does not exist', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(
      ok({ path: 'a.rs', base: side('old\n'), head: null, diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } }),
    );
    api = createTestApi({ gitReviewFileDiff });
    const source = { kind: 'snapshot', snapshotId: 's1', side: 'head', path: 'a.rs' } as const;
    const { result } = renderHook(() => useReferenceText(source, scope), { wrapper });
    await waitFor(() => expect(result.current.status).toBe('ready'));
    expect(result.current).toMatchObject({ text: null, message: expect.stringMatching(/didn't exist/) });
  });

  it('is a file at a commit, read once, never stale', async () => {
    const gitReviewFileAt = vi.fn().mockResolvedValue(ok(side('at commit\n')));
    api = createTestApi({ gitReviewFileAt });
    const source = { kind: 'commit', commit: 'd4e5f6a', path: 'a.rs' } as const;
    const { result } = renderHook(() => useReferenceText(source, scope), { wrapper });
    await waitFor(() => expect(result.current).toEqual({ status: 'ready', text: 'at commit\n', message: null }));
    expect(gitReviewFileAt).toHaveBeenCalledWith('r1', 'a.rs', 'd4e5f6a');
    renderHook(() => useReferenceText(source, scope), { wrapper });
    expect(gitReviewFileAt).toHaveBeenCalledTimes(1);
  });

  it('is a file as the folder holds it, cached under folderFileKey so saveFile invalidates it', async () => {
    const explorerReadFile = vi
      .fn()
      .mockResolvedValueOnce(
        ok({ root: '/code/lattice', path: 'a.rs', text: 'on disk\n', lineCount: 1, sizeBytes: 8, language: 'rust', binary: false, tooLarge: false }),
      )
      .mockResolvedValueOnce(
        ok({ root: '/code/lattice', path: 'a.rs', text: 'updated\n', lineCount: 1, sizeBytes: 8, language: 'rust', binary: false, tooLarge: false }),
      );
    api = createTestApi({ explorerReadFile });
    const { result } = renderHook(() => useReferenceText({ kind: 'disk', path: 'a.rs' }, scope), { wrapper });
    await waitFor(() => expect(result.current).toEqual({ status: 'ready', text: 'on disk\n', message: null }));
    expect(explorerReadFile).toHaveBeenCalledWith('/code/lattice', 'a.rs');

    await client.invalidateQueries({ queryKey: ['explorer', 'file', '/code/lattice', 'a.rs'] });
    await waitFor(() => expect(result.current).toEqual({ status: 'ready', text: 'updated\n', message: null }));
  });

  it('has no disk to read for a review with no folder, and does not try', () => {
    const explorerReadFile = vi.fn();
    api = createTestApi({ explorerReadFile });
    const { result } = renderHook(() => useReferenceText({ kind: 'disk', path: 'a.rs' }, { ...scope, root: null }), { wrapper });
    expect(result.current).toEqual({ status: 'error', message: expect.stringMatching(/no folder/) });
    expect(explorerReadFile).not.toHaveBeenCalled();
  });

  it('says what the backend said when a read fails', async () => {
    api = createTestApi({ gitReviewFileAt: vi.fn().mockResolvedValue(failed('That commit is not in this repository.')) });
    const { result } = renderHook(() => useReferenceText({ kind: 'commit', commit: 'ffff', path: 'a.rs' }, scope), { wrapper });
    await waitFor(() => expect(result.current).toEqual({ status: 'error', message: 'That commit is not in this repository.' }));
  });

  it('reads nothing while there is nothing to open', () => {
    const gitReviewFileDiff = vi.fn();
    const gitReviewFileAt = vi.fn();
    const explorerReadFile = vi.fn();
    api = createTestApi({ gitReviewFileDiff, gitReviewFileAt, explorerReadFile });
    renderHook(() => useReferenceText(null, scope), { wrapper });
    expect(gitReviewFileDiff).not.toHaveBeenCalled();
    expect(gitReviewFileAt).not.toHaveBeenCalled();
    expect(explorerReadFile).not.toHaveBeenCalled();
  });
});
