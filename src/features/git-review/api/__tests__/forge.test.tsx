import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';
import { ErrorCode } from '@/types/api/errorCodes';

import { failed, ok, reviewFixture } from '../../__tests__/fixtures';
import {
  changeRequestFixture,
  hostFixture,
  linkedReviewFixture,
  projectFixture,
  refFixture,
  userFixture,
} from '../../components/forge/__tests__/forgeFixtures';
import { discussionKeys } from '../discussions';
import {
  applyForgeChanged,
  BACKOFF_MS,
  forgeKeys,
  IDLE_RUNS_BEFORE_BACKOFF,
  POLL_MS,
  useChangeRequest,
  useChangeRequests,
  useForgeHosts,
  useForgeProjects,
  useForgeSync,
  useOpenChangeRequest,
  useRemoteImages,
  useRemoveForgeHost,
  useSaveForgeHost,
  useSyncForge,
  useTestForgeHost,
  useTimeline,
} from '../forge';
import { gitReviewKeys, useRefreshReview } from '../queries';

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

/** What a host being saved or removed makes stale. */
const HOST_CHANGED = [
  forgeKeys.hosts,
  forgeKeys.listsAll,
  forgeKeys.projectsAll,
  forgeKeys.changeRequestsAll,
  forgeKeys.timelinesAll,
];

const outcome = (over: Partial<Wire.SyncOutcomeDto> = {}): Wire.SyncOutcomeDto => ({
  changed: false,
  newThreads: 0,
  updatedThreads: 0,
  removedThreads: 0,
  headMoved: false,
  ...over,
});

describe('the keys', () => {
  it('nest, so a write can name every list it makes stale', () => {
    const query = { reviewRequested: false, mine: false, open: true, text: null };
    expect(forgeKeys.list('h', 'a/b', query).slice(0, forgeKeys.listsAll.length)).toEqual(forgeKeys.listsAll);
    expect(forgeKeys.projects('/code').slice(0, forgeKeys.projectsAll.length)).toEqual(forgeKeys.projectsAll);
    expect(forgeKeys.changeRequest('r1').slice(0, forgeKeys.changeRequestsAll.length)).toEqual(forgeKeys.changeRequestsAll);
    expect(forgeKeys.timeline('r1').slice(0, forgeKeys.timelinesAll.length)).toEqual(forgeKeys.timelinesAll);
    // The lists of requests are not the requests of a review: one's key never starts with the other's.
    expect(forgeKeys.listsAll).not.toEqual(forgeKeys.changeRequestsAll);
    for (const key of [forgeKeys.hosts, forgeKeys.changeRequest('r1'), forgeKeys.timeline('r1'), forgeKeys.image('r1', 'u')]) {
      expect(key.slice(0, gitReviewKeys.all.length)).toEqual(gitReviewKeys.all);
    }
    expect(forgeKeys.changeRequest('r1')).not.toEqual(forgeKeys.changeRequest('r2'));
  });
});

describe('the hosts', () => {
  it('are read, and listed once for every reader', async () => {
    const gitReviewForgeHosts = vi.fn().mockResolvedValue(ok([hostFixture()]));
    api = createTestApi({ gitReviewForgeHosts });
    const first = renderHook(() => useForgeHosts(), { wrapper });
    renderHook(() => useForgeHosts(), { wrapper });
    await waitFor(() => expect(first.result.current.data).toHaveLength(1));
    expect(gitReviewForgeHosts).toHaveBeenCalledTimes(1);
  });

  it('are not read while not asked for', () => {
    const gitReviewForgeHosts = vi.fn();
    api = createTestApi({ gitReviewForgeHosts });
    renderHook(() => useForgeHosts(false), { wrapper });
    expect(gitReviewForgeHosts).not.toHaveBeenCalled();
  });

  it('make the hosts, every change request list, the projects and every linked change request stale when one is saved or removed', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture()));
    const gitReviewRemoveForgeHost = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSaveForgeHost, gitReviewRemoveForgeHost });
    const save = renderHook(() => useSaveForgeHost(), { wrapper });
    await run(save.result, { host: 'git.example.com', kind: 'gitlab', token: 'secret' });
    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({ host: 'git.example.com', kind: 'gitlab', token: 'secret' });
    expect(invalidatedKeys()).toEqual(HOST_CHANGED);

    invalidated.mockClear();
    const remove = renderHook(() => useRemoveForgeHost(), { wrapper });
    await run(remove.result, { host: 'git.example.com' });
    expect(gitReviewRemoveForgeHost).toHaveBeenCalledWith('git.example.com');
    expect(invalidatedKeys()).toEqual(HOST_CHANGED);
  });

  it('say who the token is for, and read the list again whether or not the host accepted it', async () => {
    const gitReviewTestForgeHost = vi.fn().mockResolvedValueOnce(ok(userFixture())).mockResolvedValueOnce(failed('Bad credentials'));
    api = createTestApi({ gitReviewTestForgeHost });
    const { result } = renderHook(() => useTestForgeHost(), { wrapper });
    await run(result, { host: 'git.example.com' });
    expect(invalidatedKeys()).toEqual([forgeKeys.hosts]);
    await act(async () => {
      await expect(result.current.mutateAsync({ host: 'git.example.com' })).rejects.toThrow('Bad credentials');
    });
    expect(invalidatedKeys()).toEqual([forgeKeys.hosts, forgeKeys.hosts]);
  });
});

describe('the projects and their change requests', () => {
  it('are read for a repository, and not without one', async () => {
    const gitReviewForgeProjects = vi.fn().mockResolvedValue(ok([projectFixture()]));
    api = createTestApi({ gitReviewForgeProjects });
    const { result } = renderHook(() => useForgeProjects('/code/app'), { wrapper });
    await waitFor(() => expect(result.current.data).toEqual([projectFixture()]));
    expect(gitReviewForgeProjects).toHaveBeenCalledWith('/code/app');
    renderHook(() => useForgeProjects(null), { wrapper });
    expect(gitReviewForgeProjects).toHaveBeenCalledTimes(1);
  });

  it('are listed for a project and a query, each query on its own', async () => {
    const gitReviewListChangeRequests = vi.fn().mockResolvedValue(ok([]));
    api = createTestApi({ gitReviewListChangeRequests });
    const project = projectFixture();
    const mine = { reviewRequested: false, mine: true, open: true, text: null };
    const asked = { reviewRequested: true, mine: false, open: true, text: null };
    renderHook(() => useChangeRequests(project, mine), { wrapper });
    renderHook(() => useChangeRequests(project, asked), { wrapper });
    await waitFor(() => expect(gitReviewListChangeRequests).toHaveBeenCalledTimes(2));
    expect(gitReviewListChangeRequests).toHaveBeenCalledWith(project, mine);
    expect(gitReviewListChangeRequests).toHaveBeenCalledWith(project, asked);
    renderHook(() => useChangeRequests(null, mine), { wrapper });
    expect(gitReviewListChangeRequests).toHaveBeenCalledTimes(2);
  });

  it('open the review of a change request, which is put in the cache, and the review lists are read again', async () => {
    const review = linkedReviewFixture({ id: 'r9' });
    const gitReviewOpenChangeRequest = vi.fn().mockResolvedValue(ok(review));
    api = createTestApi({ gitReviewOpenChangeRequest });
    const { result } = renderHook(() => useOpenChangeRequest(), { wrapper });
    await run(result, { target: { ref: refFixture() }, root: '/code/app' });
    expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ ref: refFixture() }, '/code/app');
    expect(client.getQueryData(gitReviewKeys.review('r9'))).toEqual(review);
    expect(invalidatedKeys()).toContainEqual(gitReviewKeys.reviewLists);
  });

  it('leave the review lists alone when the host refuses', async () => {
    api = createTestApi({ gitReviewOpenChangeRequest: vi.fn().mockResolvedValue(failed('No token for git.example.com')) });
    const { result } = renderHook(() => useOpenChangeRequest(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ target: { url: 'https://git.example.com/a/b/-/merge_requests/1' } })).rejects.toThrow(
        'No token',
      );
    });
    expect(invalidatedKeys()).toEqual([]);
  });
});

describe('a linked change request', () => {
  it('is read for the review, and not while the review is not linked', async () => {
    const gitReviewChangeRequest = vi.fn().mockResolvedValue(ok(changeRequestFixture()));
    api = createTestApi({ gitReviewChangeRequest });
    const { result } = renderHook(() => useChangeRequest('r1', true), { wrapper });
    await waitFor(() => expect(result.current.data?.title).toBe('Add column strip'));
    expect(gitReviewChangeRequest).toHaveBeenCalledWith('r1');
    renderHook(() => useChangeRequest('r2', false), { wrapper });
    expect(gitReviewChangeRequest).toHaveBeenCalledTimes(1);
  });

  it('is read again every minute while the page is visible, and not while it is hidden', async () => {
    api = createTestApi({ gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture())) });
    const { result } = renderHook(() => useChangeRequest('r1', true), { wrapper });
    await waitFor(() => expect(result.current.data).toBeDefined());
    const interval = client.getQueryCache().find({ queryKey: forgeKeys.changeRequest('r1') })?.observers[0]?.options.refetchInterval;
    expect(typeof interval).toBe('function');
    const visibility = vi.spyOn(document, 'visibilityState', 'get');
    visibility.mockReturnValue('visible');
    expect((interval as () => unknown)()).toBe(POLL_MS);
    visibility.mockReturnValue('hidden');
    expect((interval as () => unknown)()).toBe(false);
    visibility.mockRestore();
  });

  it('has a conversation, read for the review', async () => {
    const timeline: Wire.TimelineDto = { items: [{ kind: 'commits', count: 2, headSha: 'a'.repeat(40), at: 1 }], truncated: true };
    const gitReviewTimeline = vi.fn().mockResolvedValue(ok(timeline));
    api = createTestApi({ gitReviewTimeline });
    const { result } = renderHook(() => useTimeline('r1', true), { wrapper });
    await waitFor(() => expect(result.current.data).toEqual(timeline));
    expect(gitReviewTimeline).toHaveBeenCalledWith('r1');
  });

  it('has pictures that the backend fetches, one at a time, and only when asked', async () => {
    const gitReviewLoadRemoteImage = vi.fn(async (_reviewId: string, url: string) =>
      url.endsWith('bad.png') ? failed('Not an image') : ok('data:image/png;base64,AAAA'),
    );
    api = createTestApi({ gitReviewLoadRemoteImage });
    const urls = ['https://img.test/a.png', 'https://img.test/bad.png'];
    const idle = renderHook(() => useRemoteImages('r1', urls, false), { wrapper });
    expect(gitReviewLoadRemoteImage).not.toHaveBeenCalled();
    expect(idle.result.current.map((image) => image.fetchStatus)).toEqual(['idle', 'idle']);

    const asked = renderHook(() => useRemoteImages('r1', urls, true), { wrapper });
    await waitFor(() => expect(asked.result.current.every((image) => !image.isPending)).toBe(true));
    expect(gitReviewLoadRemoteImage).toHaveBeenCalledWith('r1', urls[0]);
    expect(asked.result.current.map((image) => image.data ?? null)).toEqual(['data:image/png;base64,AAAA', null]);
    expect(asked.result.current[1]?.isError).toBe(true);
  });
});

describe('what a sync made stale', () => {
  const SYNCED = [
    forgeKeys.changeRequest('r1'),
    forgeKeys.timeline('r1'),
    discussionKeys.of('r1'),
    gitReviewKeys.filesOf('r1'),
    gitReviewKeys.review('r1'),
    gitReviewKeys.reviewLists,
  ];

  it('is the change request, the conversation, the discussions and the counts they feed', async () => {
    await applyForgeChanged(client, 'r1');
    expect(invalidatedKeys()).toEqual(SYNCED);
  });

  it('is nothing when the sync found nothing', async () => {
    api = createTestApi({ gitReviewSyncForge: vi.fn().mockResolvedValue(ok(outcome())) });
    const { result } = renderHook(() => useSyncForge(), { wrapper });
    await run(result, { reviewId: 'r1' });
    expect(invalidatedKeys()).toEqual([]);
  });

  it('is all of those when it found something', async () => {
    api = createTestApi({ gitReviewSyncForge: vi.fn().mockResolvedValue(ok(outcome({ changed: true, newThreads: 1 }))) });
    const { result } = renderHook(() => useSyncForge(), { wrapper });
    await run(result, { reviewId: 'r1' });
    expect(invalidatedKeys()).toEqual(SYNCED);
  });
});

describe('the sync loop', () => {
  let gitReviewSyncForge: Mock<ApiClient['gitReviewSyncForge']>;
  let focused = true;

  const mount = (enabled = true) => renderHook(() => useForgeSync('r1', enabled), { wrapper });
  /** Lets timers and the promises they start settle. */
  const pass = (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));

  beforeEach(() => {
    vi.useFakeTimers();
    focused = true;
    vi.spyOn(document, 'hasFocus').mockImplementation(() => focused);
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
    gitReviewSyncForge = vi.fn().mockResolvedValue(ok(outcome({ changed: true })));
    api = createTestApi({ gitReviewSyncForge });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('syncs when the page opens, and says so', async () => {
    const { result } = mount();
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
    expect(gitReviewSyncForge).toHaveBeenCalledWith('r1');
    expect(result.current.status).toMatchObject({ state: 'synced', outcome: outcome({ changed: true }) });
    expect(result.current.headMoved).toBe(false);
  });

  it('does nothing while the review is not linked', async () => {
    const { result } = mount(false);
    await pass(10 * POLL_MS);
    expect(gitReviewSyncForge).not.toHaveBeenCalled();
    expect(result.current.status).toEqual({ state: 'idle' });
    await act(async () => result.current.syncNow());
    expect(gitReviewSyncForge).not.toHaveBeenCalled();
  });

  it('syncs every minute while the page is visible and focused', async () => {
    mount();
    await pass(0);
    await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(2);
    await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(3);
  });

  it('waits while the page is not focused, and goes on when it is', async () => {
    mount();
    await pass(0);
    focused = false;
    await pass(POLL_MS);
    await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
    focused = true;
    await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(2);
  });

  it('backs off to five minutes after three syncs that found nothing', async () => {
    gitReviewSyncForge.mockResolvedValue(ok(outcome()));
    mount();
    await pass(0);
    for (let run = 1; run < IDLE_RUNS_BEFORE_BACKOFF; run += 1) await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(IDLE_RUNS_BEFORE_BACKOFF);
    await pass(POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(IDLE_RUNS_BEFORE_BACKOFF);
    await pass(BACKOFF_MS - POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(IDLE_RUNS_BEFORE_BACKOFF + 1);
  });

  it('starts the count again when the reader asks for a sync', async () => {
    gitReviewSyncForge.mockResolvedValue(ok(outcome()));
    const { result } = mount();
    await pass(0);
    for (let run = 1; run < IDLE_RUNS_BEFORE_BACKOFF; run += 1) await pass(POLL_MS);
    await act(async () => result.current.syncNow());
    const before = gitReviewSyncForge.mock.calls.length;
    await pass(POLL_MS);
    expect(gitReviewSyncForge.mock.calls.length).toBe(before + 1);
  });

  it('remembers that the change request has new commits, even when a later sync is refused', async () => {
    gitReviewSyncForge.mockResolvedValueOnce(ok(outcome({ headMoved: true }))).mockResolvedValue(failed('Offline'));
    const { result } = mount();
    await pass(0);
    expect(result.current.headMoved).toBe(true);
    await pass(POLL_MS);
    expect(result.current.status).toMatchObject({ state: 'failed', message: 'Offline', rateLimited: false });
    expect(result.current.headMoved).toBe(true);
  });

  it('says when a host asked it to slow down, and waits the long time', async () => {
    api = createTestApi({
      gitReviewSyncForge: vi.fn().mockResolvedValue({
        ok: false,
        error: 'Slow down',
        details: { code: ErrorCode.RATE_LIMIT_EXCEEDED, message: 'Slow down', details: null },
      }),
    });
    const { result } = mount();
    await pass(0);
    const status = result.current.status;
    expect(status).toMatchObject({ state: 'failed', rateLimited: true, message: 'Slow down' });
    if (status.state === 'failed') expect(status.retryAt - status.at).toBe(BACKOFF_MS);
  });

  it('asks again at once after a refresh made a new round of the review', async () => {
    api = createTestApi({
      gitReviewSyncForge,
      gitReviewRefresh: vi.fn().mockResolvedValue(
        ok({ review: reviewFixture({ id: 'r1' }), moved: 0, outdated: 0, fileGone: 0 } satisfies Wire.RefreshOutcomeDto),
      ),
    });
    const { result } = renderHook(
      () => ({ sync: useForgeSync('r1', true), refresh: useRefreshReview() }),
      { wrapper },
    );
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
    await act(async () => {
      await result.current.refresh.mutateAsync({ reviewId: 'r1' });
    });
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(2);
  });

  /** The first sync stays under way until the function this returns is given its answer. */
  function holdTheFirst() {
    type Answer = Awaited<ReturnType<ApiClient['gitReviewSyncForge']>>;
    let finish: (answer: Answer) => void = () => undefined;
    gitReviewSyncForge.mockImplementationOnce(
      () =>
        new Promise<Answer>((resolve) => {
          finish = resolve;
        }),
    );
    return (answer: Answer) => finish(answer);
  }

  it('runs one sync after the one under way, however many ask for one meanwhile', async () => {
    const finish = holdTheFirst();
    const { result } = mount();
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
    act(() => {
      void result.current.syncNow();
      void result.current.syncNow();
      void result.current.syncNow();
    });
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
    finish(ok(outcome()));
    await pass(0);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(2);
  });

  it('starts none after the page has gone, though one was waiting for the sync under way', async () => {
    const finish = holdTheFirst();
    const { result, unmount } = mount();
    await pass(0);
    act(() => void result.current.syncNow());
    unmount();
    finish(ok(outcome()));
    await pass(10 * POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
  });

  it('stops when the page goes', async () => {
    const { unmount } = mount();
    await pass(0);
    unmount();
    await pass(10 * POLL_MS);
    expect(gitReviewSyncForge).toHaveBeenCalledTimes(1);
  });
});
