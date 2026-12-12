import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';

import { ok, reviewFixture } from '../../__tests__/fixtures';
import { discussionKeys } from '../discussions';
import {
  applyReviewChanged,
  parseReviewChanged,
  REVIEW_CHANGED_EVENT,
  useReviewEvents,
  type ReviewChanged,
} from '../events';
import { forgeKeys } from '../forge';
import { gitReviewKeys, useRefreshReview } from '../queries';

const changed = (over: Partial<ReviewChanged> = {}): ReviewChanged => ({
  reviewId: 'r1',
  headMoved: false,
  filesChanged: false,
  refsChanged: false,
  discussionsChanged: false,
  forgeChanged: false,
  ...over,
});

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
const staleness = () => client.getQueryData<Wire.GitReviewDto>(gitReviewKeys.review('r1'))?.staleness;

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  invalidated = watchInvalidations(client);
  api = createTestApi({});
  useToastStore.setState({ toasts: [] });
});

describe('parseReviewChanged', () => {
  it('reads the payload of the event', () => {
    expect(
      parseReviewChanged({ reviewId: 'r1', headMoved: true, filesChanged: false, refsChanged: true, discussionsChanged: false }),
    ).toEqual(changed({ headMoved: true, refsChanged: true }));
  });

  it('reads that a sync found something on the code host', () => {
    expect(parseReviewChanged({ reviewId: 'r1', forgeChanged: true, discussionsChanged: true })).toEqual(
      changed({ forgeChanged: true, discussionsChanged: true }),
    );
  });

  it('takes a flag the payload leaves out, or gives as anything but true, as false', () => {
    expect(parseReviewChanged({ reviewId: 'r1', headMoved: 'yes', discussionsChanged: 1 })).toEqual(changed());
  });

  it('is nothing for what is not an event of a review', () => {
    expect(parseReviewChanged(null)).toBeNull();
    expect(parseReviewChanged('changed')).toBeNull();
    expect(parseReviewChanged([])).toBeNull();
    expect(parseReviewChanged({ headMoved: true })).toBeNull();
    expect(parseReviewChanged({ reviewId: 7 })).toBeNull();
  });
});

describe('applyReviewChanged', () => {
  beforeEach(() => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture());
  });

  it('writes the movement into the review’s staleness, and reads nothing: a round is never rewritten under the reader', () => {
    applyReviewChanged(client, changed({ headMoved: true }));
    expect(staleness()).toEqual({ stale: true, headMoved: true, filesChanged: false, newCommits: null });
    applyReviewChanged(client, changed({ filesChanged: true }));
    expect(staleness()).toEqual({ stale: true, headMoved: false, filesChanged: true, newCommits: null });
    expect(invalidatedKeys()).toEqual([]);
  });

  it('is not stale for a ref that moved when neither the head nor the files did, and reads the pickers’ refs and commits again', () => {
    applyReviewChanged(client, changed({ refsChanged: true }));
    expect(staleness()).toEqual({ stale: false, headMoved: false, filesChanged: false, newCommits: null });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.refsAll, gitReviewKeys.commitsAll]);
  });

  it('keeps a count of new commits while the head is still away, and drops it once it is not', () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 2 } }));
    applyReviewChanged(client, changed({ headMoved: true, filesChanged: true }));
    expect(staleness()).toEqual({ stale: true, headMoved: true, filesChanged: true, newCommits: 2 });
    applyReviewChanged(client, changed({ filesChanged: true }));
    expect(staleness()?.newCommits).toBeNull();
  });

  it('is fresh again when the repository is back as the round has it', () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 1 } }));
    applyReviewChanged(client, changed());
    expect(staleness()).toEqual({ stale: false, headMoved: false, filesChanged: false, newCommits: null });
  });

  it('leaves the review as it is, the same object, when nothing differs', () => {
    const before = client.getQueryData(gitReviewKeys.review('r1'));
    applyReviewChanged(client, changed());
    expect(client.getQueryData(gitReviewKeys.review('r1'))).toBe(before);
  });

  it('puts nothing in the cache for a review that is not in it', () => {
    applyReviewChanged(client, changed({ reviewId: 'r2', headMoved: true }));
    expect(client.getQueryData(gitReviewKeys.review('r2'))).toBeUndefined();
  });

  it('reads the discussions, the files’ counts and the totals of the review and the lists again when a discussion was written elsewhere, and says nothing of the repository', () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 3 } }));
    applyReviewChanged(client, changed({ discussionsChanged: true }));
    expect(invalidatedKeys()).toEqual([
      discussionKeys.of('r1'),
      gitReviewKeys.filesOf('r1'),
      gitReviewKeys.review('r1'),
      gitReviewKeys.reviewLists,
    ]);
    expect(staleness()).toEqual({ stale: true, headMoved: true, filesChanged: false, newCommits: 3 });
  });

  it('does both for an event that says both', () => {
    applyReviewChanged(client, changed({ headMoved: true, discussionsChanged: true }));
    expect(staleness()?.stale).toBe(true);
    expect(invalidatedKeys()).toHaveLength(4);
  });
});

describe('applyReviewChanged for a sync that found something on the code host', () => {
  const SYNCED = [
    forgeKeys.changeRequest('r1'),
    forgeKeys.timeline('r1'),
    discussionKeys.of('r1'),
    gitReviewKeys.filesOf('r1'),
    gitReviewKeys.review('r1'),
    gitReviewKeys.reviewLists,
  ];
  const forge = (over: Partial<ReviewChanged> = {}) => changed({ forgeChanged: true, discussionsChanged: true, ...over });

  beforeEach(() => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture());
  });

  it('reads the change request, its conversation, the discussions and what they feed again, each once', () => {
    applyReviewChanged(client, forge());
    expect(invalidatedKeys()).toEqual(SYNCED);
  });

  it('leaves the staleness alone: what the host holds says nothing of the repository', () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture({ staleness: { stale: true, headMoved: false, filesChanged: true, newCommits: null } }));
    applyReviewChanged(client, forge());
    expect(staleness()).toEqual({ stale: true, headMoved: false, filesChanged: true, newCommits: null });
  });

  it('adds that the request has new commits, and takes back nothing of what the files said', () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture({ staleness: { stale: true, headMoved: false, filesChanged: true, newCommits: null } }));
    applyReviewChanged(client, forge({ headMoved: true }));
    expect(staleness()).toEqual({ stale: true, headMoved: true, filesChanged: true, newCommits: null });
  });
});

describe('useReviewEvents', () => {
  let handler: ((event: { payload: unknown }) => void) | undefined;
  const unlisten = vi.fn();
  let calls: string[];

  beforeEach(() => {
    handler = undefined;
    unlisten.mockReset();
    calls = [];
    vi.mocked(listen).mockReset();
    vi.mocked(listen).mockImplementation(((_name: string, callback: (event: { payload: unknown }) => void) => {
      handler = callback;
      return Promise.resolve(unlisten);
    }) as unknown as typeof listen);
    api = createTestApi({
      gitReviewWatch: vi.fn(async (reviewId: string) => {
        calls.push(`watch ${reviewId}`);
        return ok(null);
      }),
      gitReviewUnwatch: vi.fn(async (reviewId: string) => {
        calls.push(`unwatch ${reviewId}`);
        return ok(null);
      }),
    });
  });

  it('watches the review while the page shows it, and lets it go after', async () => {
    const { unmount } = renderHook(() => useReviewEvents('r1'), { wrapper });
    await waitFor(() => expect(calls).toEqual(['watch r1']));
    unmount();
    await waitFor(() => expect(calls).toEqual(['watch r1', 'unwatch r1']));
  });

  it('lets the old review go before it watches the new one', async () => {
    const { rerender } = renderHook(({ id }) => useReviewEvents(id), { wrapper, initialProps: { id: 'r1' } });
    rerender({ id: 'r2' });
    await waitFor(() => expect(calls).toEqual(['watch r1', 'unwatch r1', 'watch r2']));
  });

  it('goes on when a watch is refused, since the page still works without one', async () => {
    api = createTestApi({
      gitReviewWatch: vi.fn().mockRejectedValue(new Error('no repository')),
      gitReviewUnwatch: vi.fn(async (reviewId: string) => {
        calls.push(`unwatch ${reviewId}`);
        return ok(null);
      }),
    });
    const { unmount } = renderHook(() => useReviewEvents('r1'), { wrapper });
    unmount();
    await waitFor(() => expect(calls).toEqual(['unwatch r1']));
  });

  it('listens for the event, and applies it to its own review only', async () => {
    client.setQueryData(gitReviewKeys.review('r1'), reviewFixture());
    renderHook(() => useReviewEvents('r1'), { wrapper });
    await waitFor(() => expect(handler).toBeDefined());
    expect(vi.mocked(listen).mock.calls[0]?.[0]).toBe(REVIEW_CHANGED_EVENT);
    act(() => handler?.({ payload: { ...changed({ reviewId: 'r2', headMoved: true }) } }));
    expect(staleness()?.stale).toBe(false);
    act(() => handler?.({ payload: changed({ headMoved: true }) }));
    expect(staleness()?.stale).toBe(true);
    act(() => handler?.({ payload: 'nonsense' }));
    expect(staleness()?.stale).toBe(true);
  });

  it('is the one listener for a sync’s event too, which the page asks no second listener for', async () => {
    renderHook(() => useReviewEvents('r1'), { wrapper });
    await waitFor(() => expect(handler).toBeDefined());
    expect(listen).toHaveBeenCalledTimes(1);
    act(() => handler?.({ payload: { ...changed({ reviewId: 'r2' }), forgeChanged: true } }));
    expect(invalidatedKeys()).toEqual([]);
    act(() => handler?.({ payload: { reviewId: 'r1', forgeChanged: true, discussionsChanged: true } }));
    expect(invalidatedKeys()).toContainEqual(forgeKeys.changeRequest('r1'));
    expect(invalidatedKeys()).toContainEqual(forgeKeys.timeline('r1'));
    // Once each: the five a sync makes stale, not those and the page's own three again.
    expect(invalidatedKeys()).toHaveLength(6);
  });

  it('stops listening when the page goes, even if the listener was not ready yet', async () => {
    const { unmount } = renderHook(() => useReviewEvents('r1'), { wrapper });
    unmount();
    await waitFor(() => expect(unlisten).toHaveBeenCalledTimes(1));
  });

  describe('what a refresh did to the discussions', () => {
    const outcome = (reviewId = 'r1'): Wire.RefreshOutcomeDto => ({
      review: reviewFixture({ id: reviewId, snapshot: { ...reviewFixture().snapshot, id: 's2', sequence: 2 } }),
      moved: 2,
      outdated: 1,
      fileGone: 0,
    });
    const titles = () => useToastStore.getState().toasts.map((toast) => toast.title);

    it('is told in a toast, whoever asked for the refresh', async () => {
      api = createTestApi({
        gitReviewWatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewUnwatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewRefresh: vi.fn().mockResolvedValue(ok(outcome())),
      });
      const { result } = renderHook(
        () => {
          useReviewEvents('r1');
          return useRefreshReview();
        },
        { wrapper },
      );
      await act(async () => {
        await result.current.mutateAsync({ reviewId: 'r1' });
      });
      expect(titles()).toEqual(['Refreshed to round 2']);
      expect(useToastStore.getState().toasts[0]?.message).toBe('2 discussions moved · 1 outdated');
    });

    it('makes the discussions be read again, since the backend moved every one with the round', async () => {
      api = createTestApi({
        gitReviewWatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewUnwatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewRefresh: vi.fn().mockResolvedValue(ok(outcome())),
      });
      const { result } = renderHook(
        () => {
          useReviewEvents('r1');
          return useRefreshReview();
        },
        { wrapper },
      );
      await act(async () => {
        await result.current.mutateAsync({ reviewId: 'r1' });
      });
      expect(invalidatedKeys()).toContainEqual(discussionKeys.of('r1'));
    });

    it('is not told for another review’s refresh', async () => {
      api = createTestApi({
        gitReviewWatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewUnwatch: vi.fn().mockResolvedValue(ok(null)),
        gitReviewRefresh: vi.fn().mockResolvedValue(ok(outcome('r9'))),
      });
      const { result } = renderHook(
        () => {
          useReviewEvents('r1');
          return useRefreshReview();
        },
        { wrapper },
      );
      await act(async () => {
        await result.current.mutateAsync({ reviewId: 'r9' });
      });
      expect(titles()).toEqual([]);
      expect(invalidatedKeys()).not.toContainEqual(discussionKeys.of('r1'));
    });
  });
});
