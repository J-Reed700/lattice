import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

import { discussionFixture } from '../../__tests__/discussionFixtures';
import { failed, ok } from '../../__tests__/fixtures';
import { ownCommentFixture } from '../../components/forge/__tests__/forgeFixtures';
import { discussionKeys } from '../discussions';
import { forgeKeys } from '../forge';
import {
  useCommentNow,
  usePostTimelineComment,
  useQueueForReview,
  useSetForgeResolved,
  useSetPublishMode,
  useSubmitForgeReview,
} from '../forgePublish';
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

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  invalidated = watchInvalidations(client);
  api = createTestApi({});
});

async function run<Variables>(result: { current: { mutateAsync: (variables: Variables) => Promise<unknown> } }, variables: Variables) {
  await act(async () => {
    await result.current.mutateAsync(variables);
  });
}

/** Every write to the host changes these: its comments, the change request, its conversation, the files' counts and the totals of the review and of the review lists. */
const PUBLISHED = [
  discussionKeys.of('r1'),
  forgeKeys.changeRequest('r1'),
  forgeKeys.timeline('r1'),
  gitReviewKeys.review('r1'),
  gitReviewKeys.filesOf('r1'),
  gitReviewKeys.reviewLists,
];

/** A change of publish mode is Lattice's own: the host is not asked, so the change request is left as it is. */
const GATHERED = [discussionKeys.of('r1'), gitReviewKeys.filesOf('r1'), gitReviewKeys.review('r1'), gitReviewKeys.reviewLists];

describe('gathering comments into the review', () => {
  it('sends the comments and the mode, and makes the discussions and the counts stale', async () => {
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSetPublishMode });
    const { result } = renderHook(() => useSetPublishMode(), { wrapper });
    await run(result, { reviewId: 'r1', commentIds: ['c1', 'c2'], mode: 'pending' });
    expect(gitReviewSetPublishMode).toHaveBeenCalledWith(['c1', 'c2'], 'pending');
    expect(invalidatedKeys()).toEqual(GATHERED);
  });

  it('reads them again when it fails too, since the backend may have changed some', async () => {
    api = createTestApi({ gitReviewSetPublishMode: vi.fn().mockResolvedValue(failed('That comment is gone')) });
    const { result } = renderHook(() => useSetPublishMode(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', commentIds: ['c1'], mode: 'local' })).rejects.toThrow('gone');
    });
    expect(invalidatedKeys()).toEqual(GATHERED);
  });

  it('gathers the newest comment of the reader’s that has not been, after it is written', async () => {
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSetPublishMode });
    const { result } = renderHook(() => useQueueForReview('r1'), { wrapper });
    const discussion = discussionFixture({
      comments: [
        ownCommentFixture({ id: 'older', publishState: 'local', createdAt: 1 }),
        ownCommentFixture({ id: 'newer', publishState: 'local', createdAt: 2 }),
      ],
    });
    await act(async () => result.current(discussion));
    expect(gitReviewSetPublishMode).toHaveBeenCalledTimes(1);
    expect(gitReviewSetPublishMode).toHaveBeenCalledWith(['newer'], 'pending');
  });

  it('does not reject when the comment could not be gathered: it stays in Lattice with its badge', async () => {
    api = createTestApi({ gitReviewSetPublishMode: vi.fn().mockResolvedValue(failed('This host takes no comments')) });
    const { result } = renderHook(() => useQueueForReview('r1'), { wrapper });
    await act(async () => {
      await expect(result.current(discussionFixture({ comments: [ownCommentFixture({ id: 'c1', publishState: 'local' })] }))).resolves.toBeUndefined();
    });
  });

  it('leaves a discussion with nothing of the reader’s waiting alone', async () => {
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSetPublishMode });
    const { result } = renderHook(() => useQueueForReview('r1'), { wrapper });
    await act(async () => result.current(discussionFixture({ comments: [ownCommentFixture({ publishState: 'published' })] })));
    expect(gitReviewSetPublishMode).not.toHaveBeenCalled();
  });
});

describe('posting', () => {
  it('a comment can be posted on its file when its lines cannot hold it', async () => {
    const gitReviewCommentNow = vi.fn().mockResolvedValue(ok(ownCommentFixture({ id: 'c1', publishState: 'published' })));
    api = createTestApi({ gitReviewCommentNow });
    const { result } = renderHook(() => useCommentNow(), { wrapper });
    await run(result, { reviewId: 'r1', commentId: 'c1', asFile: true });
    expect(gitReviewCommentNow).toHaveBeenCalledWith('c1', true);
  });

  it('a comment now makes everything the host holds stale, whether or not the host took it', async () => {
    const posted = ownCommentFixture({ id: 'c1', publishState: 'published' });
    const gitReviewCommentNow = vi.fn().mockResolvedValueOnce(ok(posted)).mockResolvedValueOnce(failed('The lines are not in the diff'));
    api = createTestApi({ gitReviewCommentNow });
    const { result } = renderHook(() => useCommentNow(), { wrapper });
    await run(result, { reviewId: 'r1', commentId: 'c1' });
    expect(gitReviewCommentNow).toHaveBeenCalledWith('c1', false);
    expect(invalidatedKeys()).toEqual(PUBLISHED);

    invalidated.mockClear();
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', commentId: 'c1' })).rejects.toThrow('not in the diff');
    });
    expect(invalidatedKeys()).toEqual(PUBLISHED);
  });

  it('a review is sent with its summary and verdict, and what did not go comes back as the answer', async () => {
    const outcome: Wire.SubmitOutcomeDto = {
      published: 2,
      failed: [{ commentId: 'c3', error: 'The lines are not in the diff' }],
      summaryError: null,
      resolveErrors: [],
      verdictApplied: false,
      verdictError: null,
      webUrl: 'https://git.example.com/review/1',
    };
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome));
    api = createTestApi({ gitReviewSubmitForgeReview });
    const { result } = renderHook(() => useSubmitForgeReview(), { wrapper });
    await run(result, { reviewId: 'r1', body: 'Mostly fine', verdict: 'requestChanges', fileCommentIds: ['c3'] });
    expect(gitReviewSubmitForgeReview).toHaveBeenCalledWith('r1', 'Mostly fine', 'requestChanges', ['c3']);
    await waitFor(() => expect(result.current.data).toEqual(outcome));
    expect(invalidatedKeys()).toEqual(PUBLISHED);
  });

  it('a review the host refused reads everything again, since part of it may have gone', async () => {
    api = createTestApi({ gitReviewSubmitForgeReview: vi.fn().mockResolvedValue(failed('New commits since this round')) });
    const { result } = renderHook(() => useSubmitForgeReview(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', body: '', verdict: 'comment' })).rejects.toThrow('New commits');
    });
    expect(invalidatedKeys()).toEqual(PUBLISHED);
  });

  it('resolving a thread on the host, and commenting on the change request, make the same things stale', async () => {
    const gitReviewSetForgeResolved = vi.fn().mockResolvedValue(ok(discussionFixture({ state: 'resolved' })));
    const gitReviewPostTimelineComment = vi.fn().mockResolvedValue(
      ok({ kind: 'comment', id: 't1', author: { login: 'me', name: null, avatar: null, webUrl: '' }, bodyMd: 'Thanks', at: 1, webUrl: null }),
    );
    api = createTestApi({ gitReviewSetForgeResolved, gitReviewPostTimelineComment });
    const resolve = renderHook(() => useSetForgeResolved(), { wrapper });
    await run(resolve.result, { reviewId: 'r1', discussionId: 'd1', resolved: true });
    expect(gitReviewSetForgeResolved).toHaveBeenCalledWith('d1', true);
    expect(invalidatedKeys()).toEqual(PUBLISHED);

    invalidated.mockClear();
    const post = renderHook(() => usePostTimelineComment(), { wrapper });
    await run(post.result, { reviewId: 'r1', body: 'Thanks' });
    expect(gitReviewPostTimelineComment).toHaveBeenCalledWith('r1', 'Thanks');
    expect(invalidatedKeys()).toEqual(PUBLISHED);
  });
});
