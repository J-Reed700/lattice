import type { ReactNode } from 'react';

import { renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { apiWrapper } from '@/tests/renderWithApi';

import {
  changeRequestFixture,
  hostFixture,
  linkedReviewFixture,
  READ_ONLY_CAPABILITIES,
  summaryFixture,
} from './forgeFixtures';
import { failed, ok, reviewFixture } from '../../../__tests__/fixtures';
import { ForgeReviewProvider, useForgeSyncState, useForgeWords, useLinkedReview } from '../ForgeReviewContext';

type Api = Parameters<typeof apiWrapper>[0];

function inReview<T = ReturnType<typeof useLinkedReview>>(
  review: Wire.GitReviewDto | undefined,
  api: Api = {},
  read: () => T = useLinkedReview as () => T,
) {
  const backend = {
    gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([hostFixture()])),
    gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture())),
    gitReviewSyncForge: vi.fn().mockResolvedValue(ok({ changed: false, newThreads: 0, updatedThreads: 0, removedThreads: 0, headMoved: false })),
    ...api,
  };
  const Backend = apiWrapper(backend);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Backend>
      <ForgeReviewProvider review={review}>{children}</ForgeReviewProvider>
    </Backend>
  );
  return { ...renderHook(read, { wrapper }), ...backend };
}

describe('a review of local changes', () => {
  it('provides nothing, and asks the host for nothing', () => {
    const { result, gitReviewChangeRequest, gitReviewForgeHosts, gitReviewSyncForge } = inReview(reviewFixture());
    expect(result.current).toBeNull();
    expect(gitReviewChangeRequest).not.toHaveBeenCalled();
    expect(gitReviewForgeHosts).not.toHaveBeenCalled();
    expect(gitReviewSyncForge).not.toHaveBeenCalled();
  });

  it('is what a review that has not loaded is', () => {
    const { result, gitReviewChangeRequest } = inReview(undefined);
    expect(result.current).toBeNull();
    expect(gitReviewChangeRequest).not.toHaveBeenCalled();
  });

  it('speaks neutrally of the host', () => {
    const { result } = inReview(reviewFixture(), {}, useForgeWords);
    expect(result.current).toMatchObject({ host: 'the code host', noun: 'change request' });
  });
});

describe('a review linked to a change request', () => {
  it('reads it, with the words of the forge its host is and what that host allows', async () => {
    const { result, gitReviewChangeRequest } = inReview(linkedReviewFixture());
    await waitFor(() => expect((result.current as { changeRequest: unknown } | null)?.changeRequest).toBeDefined());
    const linked = result.current as NonNullable<ReturnType<typeof useLinkedReview>>;
    expect(gitReviewChangeRequest).toHaveBeenCalledWith('r1');
    expect(linked.summary).toEqual(summaryFixture());
    expect(linked.source).toBe('forge');
    expect(linked.labels).toMatchObject({ host: 'GitLab', noun: 'merge request' });
    expect(linked.capabilities?.readOnly).toBe(false);
    expect(linked.problem).toBeNull();
  });

  it('knows nothing of what the host allows until the change request has loaded, so offers nothing', () => {
    const { result } = inReview(linkedReviewFixture(), { gitReviewChangeRequest: vi.fn().mockReturnValue(new Promise(() => undefined)) });
    expect(result.current?.changeRequest).toBeUndefined();
    expect(result.current).toMatchObject({ capabilities: null, problem: null });
  });

  it('says what the host allows as the host does, a read-only one included', async () => {
    const { result } = inReview(linkedReviewFixture(), {
      gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture({ capabilities: READ_ONLY_CAPABILITIES }))),
    });
    await waitFor(() => expect(result.current?.capabilities).toEqual(READ_ONLY_CAPABILITIES));
  });

  it('says why the change request could not be read', async () => {
    const { result } = inReview(linkedReviewFixture(), {
      gitReviewChangeRequest: vi.fn().mockResolvedValue(failed('No token for git.example.com')),
    });
    await waitFor(() => expect(result.current?.problem).toBe('No token for git.example.com'));
    expect(result.current?.capabilities).toBeNull();
  });

  it('speaks neutrally when its host is not one Lattice knows any more', async () => {
    const { result, gitReviewForgeHosts } = inReview(linkedReviewFixture(), { gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([])) });
    await waitFor(() => expect(gitReviewForgeHosts).toHaveBeenCalled());
    await waitFor(() => expect(result.current?.changeRequest).toBeDefined());
    expect(result.current?.labels).toMatchObject({ host: 'the code host' });
  });

  it('is told where the code is read from', () => {
    const { result } = inReview(linkedReviewFixture({ source: 'local' }));
    expect(result.current?.source).toBe('local');
  });

  it('keeps in step with its host from the start', async () => {
    const { gitReviewSyncForge } = inReview(linkedReviewFixture());
    await waitFor(() => expect(gitReviewSyncForge).toHaveBeenCalledWith('r1'));
  });

  it('separates sync updates into ForgeSyncContext without changing the LinkedReview identity', async () => {
    let resolveSync: ((value: ReturnType<typeof ok<Wire.SyncOutcomeDto>>) => void) | null = null;
    const gitReviewSyncForge = vi.fn(
      () =>
        new Promise<ReturnType<typeof ok<Wire.SyncOutcomeDto>>>((resolve) => {
          resolveSync = resolve;
        }),
    );
    const { result } = inReview(
      linkedReviewFixture(),
      { gitReviewSyncForge },
      () => ({ linked: useLinkedReview(), sync: useForgeSyncState() }),
    );
    await waitFor(() => expect(result.current.linked?.changeRequest).toBeDefined());
    expect(result.current.sync?.status.state).toBe('syncing');
    const linkedBefore = result.current.linked;

    resolveSync!(ok({ changed: false, newThreads: 0, updatedThreads: 0, removedThreads: 0, headMoved: true }));
    await waitFor(() => expect(result.current.sync?.status.state).toBe('synced'));
    expect(result.current.sync?.headMoved).toBe(true);
    expect(result.current.linked).toBe(linkedBefore);
  });
});
