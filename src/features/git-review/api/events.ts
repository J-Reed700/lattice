import { useEffect } from 'react';

import { useQueryClient, type QueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';

import { useApi, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';
import { logger } from '@/utils/logger';

import { discussionKeys } from './discussions';
import { applyForgeChanged } from './forge';
import { gitReviewKeys } from './queries';
import { describeRefreshOutcome, isRefreshOutcome } from '../model/staleness';

/**
 * What the backend tells the page while a review is open (design §6.7,
 * §12.7): the repository moved on from the round on screen, or a discussion
 * was written outside the page's own mutations (a model's draft during a
 * turn). Staleness goes into the review's data and never into a diff: a
 * round is pinned, and a column that rewrote itself would lose the reader's
 * place (design §4.3). A sync that found something on the code host of a
 * linked change request arrives as the same event, so the page has the one
 * listener.
 */

export const REVIEW_CHANGED_EVENT = 'git-review://changed';

/** The payload of `git-review://changed`, as the backend sends it. */
export type ReviewChanged = Wire.ReviewChangedDto;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** The event's payload if it is one; anything else is not ours to act on. A flag it leaves out is false. */
export function parseReviewChanged(payload: unknown): ReviewChanged | null {
  if (!isRecord(payload) || typeof payload.reviewId !== 'string') return null;
  const flag = (name: Exclude<keyof ReviewChanged, 'reviewId'>) => payload[name] === true;
  return {
    reviewId: payload.reviewId,
    headMoved: flag('headMoved'),
    filesChanged: flag('filesChanged'),
    refsChanged: flag('refsChanged'),
    discussionsChanged: flag('discussionsChanged'),
    forgeChanged: flag('forgeChanged'),
  };
}

/**
 * The review with the repository's movement written into it; the review itself when nothing differs. A ref that
 * moved is not the round's staleness: the head and the files say whether the round is behind, as the backend's
 * own reading of the review does, and a branch or tag the comparison does not name moves neither.
 */
function withStaleness(review: Wire.GitReviewDto, event: ReviewChanged): Wire.GitReviewDto {
  const { headMoved, filesChanged } = event;
  const next: Wire.StalenessDto = {
    stale: headMoved || filesChanged,
    headMoved,
    filesChanged,
    // The event does not count commits: what was counted stays while the head is still away.
    newCommits: headMoved ? review.staleness.newCommits : null,
  };
  const same = (Object.keys(next) as Array<keyof Wire.StalenessDto>).every((key) => next[key] === review.staleness[key]);
  return same ? review : { ...review, staleness: next };
}

/** The review stale for the new commits the code host reports, and otherwise as it was: what it says of the files is not the host's to take back. */
function withForgeHead(review: Wire.GitReviewDto): Wire.GitReviewDto {
  const { staleness } = review;
  return staleness.stale && staleness.headMoved ? review : { ...review, staleness: { ...staleness, stale: true, headMoved: true } };
}

/**
 * Puts one event into the cache. The movement of the repository (the banner,
 * the lit Refresh) is written into the review's data, with no read; refs that
 * moved make the pickers' lists of refs and commits read again; a discussion
 * written elsewhere makes the lists, the files' counts and the review's totals
 * read again. An event that only says a discussion changed says nothing of the
 * repository, so it leaves the staleness as it is.
 *
 * A sync's event (`forgeChanged`) says what the code host holds, not how the
 * repository stands against the round: it can only add that the request has
 * new commits, and it makes the change request, its conversation, the
 * discussions and what they feed read again, once.
 */
export function applyReviewChanged(client: QueryClient, event: ReviewChanged): void {
  if (event.forgeChanged) {
    if (event.headMoved) {
      client.setQueryData<Wire.GitReviewDto>(
        gitReviewKeys.review(event.reviewId),
        (review) => review && withForgeHead(review),
      );
    }
    void applyForgeChanged(client, event.reviewId);
    return;
  }
  const moved = event.headMoved || event.filesChanged;
  if (moved || !event.discussionsChanged) {
    client.setQueryData<Wire.GitReviewDto>(
      gitReviewKeys.review(event.reviewId),
      (review) => review && withStaleness(review, event),
    );
  }
  if (event.refsChanged) {
    for (const queryKey of [gitReviewKeys.refsAll, gitReviewKeys.commitsAll]) {
      void client.invalidateQueries({ queryKey });
    }
  }
  if (event.discussionsChanged) {
    for (const queryKey of [
      discussionKeys.of(event.reviewId),
      gitReviewKeys.filesOf(event.reviewId),
      gitReviewKeys.review(event.reviewId),
    ]) {
      void client.invalidateQueries({ queryKey });
    }
  }
}

/**
 * Watching and unwatching go one after another, in the order they were asked
 * for: leaving one review and opening another asks for both at once, and the
 * page holds one watch at a time, so the backend must not see the new watch
 * before the old one is let go.
 */
let watching: Promise<unknown> = Promise.resolve();

function inOrder(step: () => Promise<unknown>): void {
  watching = watching.then(step).catch((error: unknown) => {
    // Without a watch the page still works; it just learns of changes when it is next read.
    logger.warn('Review could not change what it watches', { component: 'useReviewEvents', error });
  });
}

function watchReview(api: ApiClient, reviewId: string): () => void {
  inOrder(() => api.gitReviewWatch(reviewId));
  return () => inOrder(() => api.gitReviewUnwatch(reviewId));
}

/**
 * Follows what a refresh did to the discussions: they are read again (the
 * backend re-anchored every one in the same step as the round), and the
 * reader is told how many moved, went outdated or lost their file. A refresh
 * is made by the toolbar, the banner and a key, each its own call, and a new
 * comparison is one too; all of them answer with the same outcome, so it is
 * read where they land, in the mutation cache.
 */
function followRefreshes(client: QueryClient, reviewId: string): () => void {
  return client.getMutationCache().subscribe((event) => {
    if (event.type !== 'updated' || event.action.type !== 'success') return;
    const outcome: unknown = event.action.data;
    if (!isRefreshOutcome(outcome) || outcome.review.id !== reviewId) return;
    void client.invalidateQueries({ queryKey: discussionKeys.of(reviewId) });
    const { title, message } = describeRefreshOutcome(outcome);
    toast.success(title, message === undefined ? undefined : { message });
  });
}

/**
 * Keeps the open review live: watches its repository while the page shows it,
 * writes what the backend reports into the cache, and follows what a refresh
 * did to the discussions. Mounted once, by the page, for the review it shows.
 */
export function useReviewEvents(reviewId: string): void {
  const client = useQueryClient();
  const api = useApi();

  useEffect(() => watchReview(api, reviewId), [api, reviewId]);

  useEffect(() => {
    const listening = listen<unknown>(REVIEW_CHANGED_EVENT, (event) => {
      const changed = parseReviewChanged(event.payload);
      if (changed?.reviewId === reviewId) applyReviewChanged(client, changed);
    }).catch(() => () => undefined);
    return () => void listening.then((unlisten) => unlisten());
  }, [client, reviewId]);

  useEffect(() => followRefreshes(client, reviewId), [client, reviewId]);
}
