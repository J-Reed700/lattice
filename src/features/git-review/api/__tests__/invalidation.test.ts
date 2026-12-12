import { QueryClient } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { conversationKeys } from '@/shared/conversations/conversationKeys';

import {
  discussionsChanged,
  forgeSynced,
  invalidate,
  publishedToHost,
  reviewDeleted,
  reviewListed,
  snapshotChanged,
} from '../invalidation';
import { discussionKeys, forgeKeys, gitReviewKeys } from '../keys';

const watchInvalidations = (queryClient: QueryClient) => vi.spyOn(queryClient, 'invalidateQueries');

let client: QueryClient;
let invalidated: ReturnType<typeof watchInvalidations>;
/** The keys `invalidateQueries` was asked about, in order. */
const keysAsked = () => invalidated.mock.calls.map(([filters]) => filters?.queryKey);
const refetchTypes = () => invalidated.mock.calls.map(([filters]) => filters?.refetchType);

beforeEach(() => {
  client = new QueryClient();
  invalidated = watchInvalidations(client);
});

describe('invalidate', () => {
  it('asks for each key in order, reading again what is on screen', async () => {
    await invalidate(client, [gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
    expect(keysAsked()).toEqual([gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
    expect(refetchTypes()).toEqual(['active', 'active']);
  });

  it('marks an entry stale without reading it when told not to', async () => {
    client.setQueryData(gitReviewKeys.review('r1'), { id: 'r1' });
    await invalidate(client, [gitReviewKeys.review('r1')], 'none');
    expect(refetchTypes()).toEqual(['none']);
    expect(client.getQueryState(gitReviewKeys.review('r1'))?.isInvalidated).toBe(true);
  });
});

describe('reviewListed', () => {
  it('is the lists the review is in, and its own detail', async () => {
    await reviewListed(client, 'r1');
    expect(keysAsked()).toEqual([gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
    expect(refetchTypes()).toEqual(['active', 'active']);
  });
});

describe('reviewDeleted', () => {
  /** What the review had of its own: the page showing it is about to leave, so none of it is read again. */
  const OWN = [
    gitReviewKeys.review('r1'),
    gitReviewKeys.filesOf('r1'),
    gitReviewKeys.diffsOf('r1'),
    discussionKeys.of('r1'),
    forgeKeys.changeRequest('r1'),
    forgeKeys.timeline('r1'),
  ];

  it('reads the lists again and only marks the review’s own entries stale', async () => {
    await reviewDeleted(client, 'r1', false);
    expect(keysAsked()).toEqual([gitReviewKeys.reviewLists, ...OWN]);
    expect(refetchTypes()).toEqual(['active', ...OWN.map(() => 'none')]);
  });

  it('adds the conversation lists and the tangents on code when its chats go with it', async () => {
    await reviewDeleted(client, 'r1', true);
    expect(keysAsked()).toEqual([
      gitReviewKeys.reviewLists,
      conversationKeys.lists,
      conversationKeys.codeTangents,
      ...OWN,
    ]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active', ...OWN.map(() => 'none')]);
  });
});

describe('snapshotChanged', () => {
  it('is the review, its file lists and the review lists', async () => {
    await snapshotChanged(client, 'r1');
    expect(keysAsked()).toEqual([gitReviewKeys.review('r1'), gitReviewKeys.filesOf('r1'), gitReviewKeys.reviewLists]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active']);
  });
});

describe('discussionsChanged', () => {
  it('is the discussions and the counts they feed: the files’, the review’s and the lists’', async () => {
    await discussionsChanged(client, 'r1');
    expect(keysAsked()).toEqual([
      discussionKeys.of('r1'),
      gitReviewKeys.filesOf('r1'),
      gitReviewKeys.review('r1'),
      gitReviewKeys.reviewLists,
    ]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active', 'active']);
  });
});

describe('publishedToHost', () => {
  it('is the discussions’ effects, and the change request and its conversation', async () => {
    await publishedToHost(client, 'r1');
    expect(keysAsked()).toEqual([
      discussionKeys.of('r1'),
      forgeKeys.changeRequest('r1'),
      forgeKeys.timeline('r1'),
      gitReviewKeys.review('r1'),
      gitReviewKeys.filesOf('r1'),
      gitReviewKeys.reviewLists,
    ]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active', 'active', 'active', 'active']);
  });
});

describe('forgeSynced', () => {
  it('is the change request, its conversation, the discussions and the counts they feed', async () => {
    await forgeSynced(client, 'r1');
    expect(keysAsked()).toEqual([
      forgeKeys.changeRequest('r1'),
      forgeKeys.timeline('r1'),
      discussionKeys.of('r1'),
      gitReviewKeys.filesOf('r1'),
      gitReviewKeys.review('r1'),
      gitReviewKeys.reviewLists,
    ]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active', 'active', 'active', 'active']);
  });
});
