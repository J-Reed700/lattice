
import { conversationKeys } from '@/shared/conversations/conversationKeys';

import { discussionKeys, forgeKeys, gitReviewKeys } from './keys';

import type { QueryClient, QueryKey } from '@tanstack/react-query';

/**
 * What each change to Review's data makes stale (design §12.7), named once.
 * A write, a backend event and the end of an AI pass that change the same
 * thing mark the same entries, so no caller keeps a list of its own that can
 * leave one out. Each effect says what changed; the entries follow from it.
 */

/**
 * Marks each key stale. Entries on screen are read again unless `refetchType`
 * is `'none'`, which leaves them to the next time they are read.
 */
export async function invalidate(
  client: QueryClient,
  keys: readonly QueryKey[],
  refetchType: 'active' | 'none' = 'active',
): Promise<void> {
  await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey, refetchType })));
}

/** A review was made, renamed or marked done: the lists it is in and its own detail. */
export function reviewListed(client: QueryClient, reviewId: string): Promise<void> {
  return invalidate(client, [gitReviewKeys.reviewLists, gitReviewKeys.review(reviewId)]);
}

/** Saved reusable review lenses changed (created, edited, or deleted). */
export function lensesChanged(client: QueryClient): Promise<void> {
  return invalidate(client, [gitReviewKeys.lenses]);
}

/**
 * A review was deleted. The lists lose it, and its chats go with it when asked,
 * so the conversation lists change too, and the tangents on code, which hang
 * from those chats' threads. The files and diffs nothing is showing are
 * dropped; its other entries are marked stale without being read: the page
 * showing it is about to leave, an entry on screen must not read a review that
 * no longer exists, and removing one under it would read it again.
 */
export async function reviewDeleted(client: QueryClient, reviewId: string, withConversations: boolean): Promise<void> {
  client.removeQueries({ queryKey: gitReviewKeys.filesOf(reviewId), type: 'inactive' });
  client.removeQueries({ queryKey: gitReviewKeys.diffsOf(reviewId), type: 'inactive' });
  const lists = [
    gitReviewKeys.reviewLists,
    ...(withConversations ? [conversationKeys.lists, conversationKeys.codeTangents] : []),
  ];
  await Promise.all([
    invalidate(client, lists),
    invalidate(
      client,
      [
        gitReviewKeys.review(reviewId),
        gitReviewKeys.filesOf(reviewId),
        gitReviewKeys.diffsOf(reviewId),
        discussionKeys.of(reviewId),
        forgeKeys.changeRequest(reviewId),
        forgeKeys.timeline(reviewId),
      ],
      'none',
    ),
  ]);
}

/**
 * A code host was saved or removed: the hosts and the lists of their projects
 * and change requests, and every change request and conversation, since a
 * token decides whether each can be read.
 */
export function hostChanged(client: QueryClient): Promise<void> {
  return invalidate(client, [
    forgeKeys.hosts,
    forgeKeys.listsAll,
    forgeKeys.projectsAll,
    forgeKeys.changeRequestsAll,
    forgeKeys.timelinesAll,
  ]);
}

/**
 * The repository's refs moved (a commit, a fetch, a branch made or deleted):
 * the pickers' lists of refs and commits. The round is pinned, so its
 * staleness is not theirs to change.
 */
export function refsChanged(client: QueryClient): Promise<void> {
  return invalidate(client, [gitReviewKeys.refsAll, gitReviewKeys.commitsAll]);
}

/**
 * A review has a new round (a refresh, or another comparison): its detail, its
 * file lists and the lists that show its counts. The caller has already put the
 * answer in the detail.
 */
export function snapshotChanged(client: QueryClient, reviewId: string): Promise<void> {
  return invalidate(client, [gitReviewKeys.review(reviewId), gitReviewKeys.filesOf(reviewId), gitReviewKeys.reviewLists]);
}

/**
 * Discussions or their comments changed (a write, an event, an AI pass that
 * ended, comments marked sent, a change of publish mode). The counts follow
 * them: each file's in the file list, the review's totals, and the totals the
 * review lists show.
 */
export function discussionsChanged(client: QueryClient, reviewId: string): Promise<void> {
  return invalidate(client, [
    discussionKeys.of(reviewId),
    gitReviewKeys.filesOf(reviewId),
    gitReviewKeys.review(reviewId),
    gitReviewKeys.reviewLists,
  ]);
}

/**
 * A write reached the code host (a comment, a verdict, a resolved thread). The
 * discussions and what hangs from them change as for any discussion, and so do
 * the change request and its conversation. It applies even when the write
 * failed part of the way, since the backend may have changed some of it.
 */
export function publishedToHost(client: QueryClient, reviewId: string): Promise<void> {
  return invalidate(client, [
    discussionKeys.of(reviewId),
    forgeKeys.changeRequest(reviewId),
    forgeKeys.timeline(reviewId),
    gitReviewKeys.review(reviewId),
    gitReviewKeys.filesOf(reviewId),
    gitReviewKeys.reviewLists,
  ]);
}

/**
 * A sync found something on the host: the change request, its conversation and
 * the discussions, with the counts they feed. A new head is not read in: the
 * round is pinned until the reader refreshes (design §4.3).
 */
export function forgeSynced(client: QueryClient, reviewId: string): Promise<void> {
  return invalidate(client, [
    forgeKeys.changeRequest(reviewId),
    forgeKeys.timeline(reviewId),
    discussionKeys.of(reviewId),
    gitReviewKeys.filesOf(reviewId),
    gitReviewKeys.review(reviewId),
    gitReviewKeys.reviewLists,
  ]);
}
