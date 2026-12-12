import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';
import { deferred } from '@/tests/deferred';

import { anchorFixture, commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { failed, ok } from '../../__tests__/fixtures';
import {
  discussionKeys,
  useAcceptDrafts,
  useAddComment,
  useAddDiscussion,
  useDeleteComment,
  useDiscussions,
  useDismissDrafts,
  useEditComment,
  useInterdiff,
  useSetDiscussionState,
} from '../discussions';
import { gitReviewKeys } from '../queries';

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
const toasts = () => useToastStore.getState().toasts;

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  invalidated = watchInvalidations(client);
  api = createTestApi({});
  useToastStore.setState({ toasts: [] });
});

async function run<Variables>(result: { current: { mutateAsync: (variables: Variables) => Promise<unknown> } }, variables: Variables) {
  await act(async () => {
    await result.current.mutateAsync(variables);
  });
}

/** What the writes change: the discussion lists (the whole review's and each file's), the files' counts and the totals of the review and of the review lists. */
const EFFECTS = [discussionKeys.of('r1'), gitReviewKeys.filesOf('r1'), gitReviewKeys.review('r1'), gitReviewKeys.reviewLists];

describe('the keys', () => {
  it('nest, so a write can name all the lists it makes stale', () => {
    expect(discussionKeys.list('r1', 'src/a.rs').slice(0, discussionKeys.of('r1').length)).toEqual(discussionKeys.of('r1'));
    expect(discussionKeys.list('r1', null).slice(0, discussionKeys.of('r1').length)).toEqual(discussionKeys.of('r1'));
    expect(discussionKeys.of('r1').slice(0, gitReviewKeys.all.length)).toEqual(gitReviewKeys.all);
    expect(discussionKeys.of('r1')).not.toEqual(discussionKeys.of('r2'));
  });
});

describe('the discussions', () => {
  it('are read for the review, or for one file', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok([discussionFixture()]));
    api = createTestApi({ gitReviewDiscussions });
    const all = renderHook(() => useDiscussions('r1'), { wrapper });
    await waitFor(() => expect(all.result.current.data).toHaveLength(1));
    expect(gitReviewDiscussions).toHaveBeenLastCalledWith('r1', null);

    renderHook(() => useDiscussions('r1', 'src/a.rs'), { wrapper });
    await waitFor(() => expect(gitReviewDiscussions).toHaveBeenLastCalledWith('r1', 'src/a.rs'));
    expect(gitReviewDiscussions).toHaveBeenCalledTimes(2);
  });

  it('are not read without a review, or while not enabled', () => {
    const gitReviewDiscussions = vi.fn();
    api = createTestApi({ gitReviewDiscussions });
    renderHook(() => useDiscussions(null), { wrapper });
    renderHook(() => useDiscussions('r1', null, false), { wrapper });
    expect(gitReviewDiscussions).not.toHaveBeenCalled();
  });
});

describe('the interdiff', () => {
  const diff = { path: 'a.rs', base: null, head: null, diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } } as Wire.FileDiffDto;
  const OPTIONS: Wire.DiffOptionsDto = { whitespace: 'ignoreTrailing', eol: 'normalize' };
  const args = { reviewId: 'r1', path: 'a.rs', fromSequence: 1, latestSequence: 3, options: OPTIONS };

  it('is read once for a pair of rounds, and again for another round to compare from or a newer latest', async () => {
    const gitReviewInterdiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewInterdiff });
    const first = renderHook(() => useInterdiff(args), { wrapper });
    await waitFor(() => expect(first.result.current.data).toEqual(diff));
    expect(gitReviewInterdiff).toHaveBeenLastCalledWith('r1', 'a.rs', 1, OPTIONS, false);

    renderHook(() => useInterdiff(args), { wrapper });
    expect(gitReviewInterdiff).toHaveBeenCalledTimes(1);

    renderHook(() => useInterdiff({ ...args, fromSequence: 2 }), { wrapper });
    await waitFor(() => expect(gitReviewInterdiff).toHaveBeenLastCalledWith('r1', 'a.rs', 2, OPTIONS, false));
    renderHook(() => useInterdiff({ ...args, latestSequence: 4 }), { wrapper });
    await waitFor(() => expect(gitReviewInterdiff).toHaveBeenCalledTimes(3));
  });

  it('is read again for other whitespace options, and for the read past the size limit, as the round’s diff is', async () => {
    const gitReviewInterdiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewInterdiff });
    renderHook(() => useInterdiff(args), { wrapper });
    const exact: Wire.DiffOptionsDto = { whitespace: 'ignoreAll', eol: 'exact' };
    renderHook(() => useInterdiff({ ...args, options: exact }), { wrapper });
    await waitFor(() => expect(gitReviewInterdiff).toHaveBeenLastCalledWith('r1', 'a.rs', 1, exact, false));
    renderHook(() => useInterdiff({ ...args, extended: true }), { wrapper });
    await waitFor(() => expect(gitReviewInterdiff).toHaveBeenLastCalledWith('r1', 'a.rs', 1, OPTIONS, true));
    expect(gitReviewInterdiff).toHaveBeenCalledTimes(3);
    expect(discussionKeys.interdiff('r1', 'a.rs', 1, 3, OPTIONS, false)).not.toEqual(discussionKeys.interdiff('r1', 'a.rs', 1, 3, OPTIONS, true));
    expect(discussionKeys.interdiff('r1', 'a.rs', 1, 3, OPTIONS, false)).not.toEqual(discussionKeys.interdiff('r1', 'a.rs', 1, 3, exact, false));
  });

  it('waits until it is enabled', () => {
    const gitReviewInterdiff = vi.fn();
    api = createTestApi({ gitReviewInterdiff });
    renderHook(() => useInterdiff({ ...args, enabled: false }), { wrapper });
    expect(gitReviewInterdiff).not.toHaveBeenCalled();
  });
});

describe('starting a discussion', () => {
  const posted = discussionFixture({ id: 'new', anchor: anchorFixture({ path: 'src/b.rs' }) });

  it('sends the anchor, kind, words and suggestion, and puts the answer in the lists that cover the file', async () => {
    const gitReviewAddDiscussion = vi.fn().mockResolvedValue(ok(posted));
    api = createTestApi({ gitReviewAddDiscussion });
    const existing = discussionFixture({ id: 'old' });
    client.setQueryData(discussionKeys.list('r1', null), [existing]);
    client.setQueryData(discussionKeys.list('r1', 'src/b.rs'), []);
    client.setQueryData(discussionKeys.list('r1', 'src/a.rs'), [existing]);
    const { result } = renderHook(() => useAddDiscussion(), { wrapper });
    const anchor = anchorFixture({ path: 'src/b.rs' });
    await run(result, { reviewId: 'r1', anchor, kind: 'must_fix' as const, body: 'Fix it', suggestion: 'x' });
    expect(gitReviewAddDiscussion).toHaveBeenCalledWith('r1', anchor, 'must_fix', 'Fix it', 'x');
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.map((d) => d.id)).toEqual(['old', 'new']);
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', 'src/b.rs'))?.map((d) => d.id)).toEqual(['new']);
    // A list for another file does not hold it.
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', 'src/a.rs'))?.map((d) => d.id)).toEqual(['old']);
    expect(invalidatedKeys()).toEqual(EFFECTS);
  });

  it('says nothing of a refusal: the composer shows it beside the text it keeps', async () => {
    api = createTestApi({ gitReviewAddDiscussion: vi.fn().mockResolvedValue(failed('A comment can’t be empty.')) });
    const { result } = renderHook(() => useAddDiscussion(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ reviewId: 'r1', anchor: anchorFixture(), kind: 'comment', body: ' ', suggestion: null }).catch(() => undefined);
    });
    await waitFor(() => expect(result.current.error?.message).toBe('A comment can’t be empty.'));
    expect(toasts()).toEqual([]);
    expect(invalidatedKeys()).toEqual([]);
  });
});

describe('replying and editing', () => {
  it('a reply replaces the discussion it is in, in every list that has it', async () => {
    const before = discussionFixture({ id: 'd1' });
    const after = discussionFixture({ id: 'd1', comments: [commentFixture(), commentFixture({ id: 'c2', body: 'Because.' })] });
    const gitReviewAddComment = vi.fn().mockResolvedValue(ok(after));
    api = createTestApi({ gitReviewAddComment });
    client.setQueryData(discussionKeys.list('r1', null), [before]);
    client.setQueryData(discussionKeys.list('r1', 'src/a.rs'), [before]);
    const { result } = renderHook(() => useAddComment(), { wrapper });
    await run(result, { reviewId: 'r1', discussionId: 'd1', kind: 'comment' as const, body: 'Because.', suggestion: null });
    expect(gitReviewAddComment).toHaveBeenCalledWith('d1', 'comment', 'Because.', null);
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.comments).toHaveLength(2);
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', 'src/a.rs'))?.[0]?.comments).toHaveLength(2);
    expect(invalidatedKeys()).toEqual(EFFECTS);
  });

  it('an edit sends what changed, and says what it does to the suggestion', async () => {
    const edited = discussionFixture({ id: 'd1', comments: [commentFixture({ body: 'Better', editedAt: 1 })] });
    const gitReviewEditComment = vi.fn().mockResolvedValue(ok(edited));
    api = createTestApi({ gitReviewEditComment });
    client.setQueryData(discussionKeys.list('r1', null), [discussionFixture({ id: 'd1' })]);
    const { result } = renderHook(() => useEditComment(), { wrapper });
    await run(result, { reviewId: 'r1', commentId: 'c1', kind: null, body: 'Better', suggestion: { action: 'replace', text: '' } });
    expect(gitReviewEditComment).toHaveBeenCalledWith('c1', { kind: null, body: 'Better', suggestion: { action: 'replace', text: '' } });
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.comments[0]?.body).toBe('Better');
    expect(invalidatedKeys()).toEqual(EFFECTS);
  });
});

describe('deleting a comment', () => {
  it('makes the lists, the file counts and the totals stale, and says if it was refused', async () => {
    const gitReviewDeleteComment = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewDeleteComment });
    const { result } = renderHook(() => useDeleteComment(), { wrapper });
    await run(result, { reviewId: 'r1', commentId: 'c1' });
    expect(gitReviewDeleteComment).toHaveBeenCalledWith('c1');
    expect(invalidatedKeys()).toEqual(EFFECTS);

    api = createTestApi({ gitReviewDeleteComment: vi.fn().mockResolvedValue(failed('That comment is on the code host.')) });
    const refused = renderHook(() => useDeleteComment(), { wrapper });
    await act(async () => {
      await refused.result.current.mutateAsync({ reviewId: 'r1', commentId: 'c2' }).catch(() => undefined);
    });
    expect(toasts().map((toast) => toast.title)).toEqual(["Couldn't delete the comment"]);
    expect(toasts()[0]?.message).toBe('That comment is on the code host.');
  });
});

describe('resolving', () => {
  const open = discussionFixture({ id: 'd1' });

  it('shows at once, then takes the backend’s answer, and reads every list again', async () => {
    const answer = deferred<{ ok: true; data: Wire.DiscussionDto }>();
    const gitReviewSetDiscussionState = vi.fn().mockReturnValue(answer.promise);
    api = createTestApi({ gitReviewSetDiscussionState });
    client.setQueryData(discussionKeys.list('r1', null), [open]);
    const { result } = renderHook(() => useSetDiscussionState(), { wrapper });
    let pending: Promise<unknown> = Promise.resolve();
    act(() => {
      pending = result.current.mutateAsync({ reviewId: 'r1', discussionId: 'd1', state: 'resolved' });
    });
    await waitFor(() => expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.state).toBe('resolved'));
    expect(gitReviewSetDiscussionState).toHaveBeenCalledWith('d1', 'resolved');
    await act(async () => {
      answer.resolve(ok({ ...open, state: 'resolved' as const }));
      await pending;
    });
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.state).toBe('resolved');
    expect(invalidatedKeys()).toEqual(expect.arrayContaining(EFFECTS));
  });

  it('goes back to what it was, and says so, when the backend refuses', async () => {
    api = createTestApi({ gitReviewSetDiscussionState: vi.fn().mockResolvedValue(failed('The review is gone.')) });
    client.setQueryData(discussionKeys.list('r1', null), [open]);
    const { result } = renderHook(() => useSetDiscussionState(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ reviewId: 'r1', discussionId: 'd1', state: 'resolved' }).catch(() => undefined);
    });
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.state).toBe('open');
    expect(toasts().map((toast) => toast.title)).toEqual(["Couldn't resolve the discussion"]);
  });

  it('says it could not reopen when reopening is refused', async () => {
    api = createTestApi({ gitReviewSetDiscussionState: vi.fn().mockResolvedValue(failed('No.')) });
    client.setQueryData(discussionKeys.list('r1', null), [{ ...open, state: 'resolved' as const }]);
    const { result } = renderHook(() => useSetDiscussionState(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ reviewId: 'r1', discussionId: 'd1', state: 'open' }).catch(() => undefined);
    });
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.state).toBe('resolved');
    expect(toasts().map((toast) => toast.title)).toEqual(["Couldn't reopen the discussion"]);
  });
});

describe('drafts', () => {
  const withDraft = discussionFixture({ id: 'd1', comments: [commentFixture(), draftFixture({ id: 'c-draft' })] });

  it('accepting makes them posted at once and goes back if refused', async () => {
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewAcceptDrafts });
    client.setQueryData(discussionKeys.list('r1', null), [withDraft]);
    const { result } = renderHook(() => useAcceptDrafts(), { wrapper });
    await run(result, { reviewId: 'r1', commentIds: ['c-draft'] });
    expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-draft']);
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.comments.map((c) => c.status)).toEqual(['posted', 'posted']);
    expect(invalidatedKeys()).toEqual(EFFECTS);

    client.setQueryData(discussionKeys.list('r1', null), [withDraft]);
    api = createTestApi({ gitReviewAcceptDrafts: vi.fn().mockResolvedValue(failed('Those drafts are gone.')) });
    const refused = renderHook(() => useAcceptDrafts(), { wrapper });
    await act(async () => {
      await refused.result.current.mutateAsync({ reviewId: 'r1', commentIds: ['c-draft'] }).catch(() => undefined);
    });
    expect(client.getQueryData<Wire.DiscussionDto[]>(discussionKeys.list('r1', null))?.[0]?.comments.map((c) => c.status)).toEqual(['posted', 'draft']);
    expect(toasts().map((toast) => toast.title)).toEqual(["Couldn't accept the drafts"]);
  });

  it('dismissing throws them away and makes the lists stale', async () => {
    const gitReviewDismissDrafts = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewDismissDrafts });
    const { result } = renderHook(() => useDismissDrafts(), { wrapper });
    await run(result, { reviewId: 'r1', commentIds: ['c-draft', 'c-other'] });
    expect(gitReviewDismissDrafts).toHaveBeenCalledWith(['c-draft', 'c-other']);
    expect(invalidatedKeys()).toEqual(EFFECTS);
  });
});
