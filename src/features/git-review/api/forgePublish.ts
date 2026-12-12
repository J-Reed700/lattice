import { useCallback } from 'react';

import { useMutation, useQueryClient, type QueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { discussionKeys } from './discussions';
import { forgeKeys } from './forge';
import { gitReviewKeys } from './queries';
import { newestLocalComment, type PublishMode } from '../model/publish';

import type { SubmitVerdict } from '../model/forgeLabels';

/**
 * Publishing to a code host and the entries each write makes stale (design
 * §11.7, §12.7). A write here is something the person did; the backend asks
 * the host, keeps what the host answered and, when part of a review failed,
 * which part. A refusal is the caller's to show, beside what was being sent.
 */

type Failure = ApiError;

/**
 * A write to the host changes the discussions (published, failed or pending
 * comments), the change request and its conversation (a comment, a verdict),
 * the review's totals, and the files' counts of discussions (a review that
 * reads the host's threads again brings new ones). It does so even when it
 * fails part of the way, so the lists are read again either way.
 */
const published = async (client: QueryClient, reviewId: string): Promise<void> => {
  await Promise.all(
    [
      discussionKeys.of(reviewId),
      forgeKeys.changeRequest(reviewId),
      forgeKeys.timeline(reviewId),
      gitReviewKeys.review(reviewId),
      gitReviewKeys.filesOf(reviewId),
    ].map((queryKey) => client.invalidateQueries({ queryKey })),
  );
};

/** Gathers comments into the review being built, or keeps them to Lattice. Nothing reaches the host. */
export function useSetPublishMode() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; commentIds: string[]; mode: PublishMode }>({
    mutationFn: async ({ commentIds, mode }) => {
      unwrapApiResult(await api.gitReviewSetPublishMode(commentIds, mode));
    },
    onSettled: (_result, _error, { reviewId }) =>
      Promise.all([
        client.invalidateQueries({ queryKey: discussionKeys.of(reviewId) }),
        client.invalidateQueries({ queryKey: gitReviewKeys.review(reviewId) }),
      ]),
  });
}

/**
 * After a comment of yours is written in a linked review, gathers it into the
 * review being built: "Add to review" is what writing a comment there means
 * (design §11.2). A discussion that holds no comment of yours waiting is left
 * alone. The caller decides whether the review is linked and writable.
 *
 * It never rejects: the comment is already written, and one that could not be
 * gathered stays in Lattice with its badge offering "Add to review" to try
 * again, so a refusal here has nothing left to stop.
 */
export function useQueueForReview(reviewId: string) {
  const { mutateAsync } = useSetPublishMode();
  return useCallback(
    async (discussion: Wire.DiscussionDto): Promise<void> => {
      const comment = newestLocalComment(discussion);
      if (!comment) return;
      try {
        await mutateAsync({ reviewId, commentIds: [comment.id], mode: 'pending' });
      } catch {
        // See above: the comment is kept, and its badge says where it stands.
      }
    },
    [mutateAsync, reviewId],
  );
}

export interface CommentNowArgs {
  reviewId: string;
  commentId: string;
  /** Post a comment whose lines can't be placed as a comment on its file. */
  asFile?: boolean;
}

/** Posts one comment to the host at once. */
export function useCommentNow() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.CommentDto, Failure, CommentNowArgs>({
    mutationFn: async ({ commentId, asFile }) => unwrapApiResult(await api.gitReviewCommentNow(commentId, asFile ?? false)),
    onSettled: (_result, _error, { reviewId }) => published(client, reviewId),
  });
}

export interface SubmitReviewArgs {
  reviewId: string;
  /** The summary the review carries. */
  body: string;
  verdict: SubmitVerdict;
  /** Comments to post as comments on their files, because their lines can't hold them. */
  fileCommentIds?: readonly string[];
}

/**
 * Publishes the pending comments with a summary and a verdict. Comments that
 * did not go come back in the outcome, and a retry sends only those.
 */
export function useSubmitForgeReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.SubmitOutcomeDto, Failure, SubmitReviewArgs>({
    mutationFn: async ({ reviewId, body, verdict, fileCommentIds }) =>
      unwrapApiResult(await api.gitReviewSubmitForgeReview(reviewId, body, verdict, fileCommentIds ?? [])),
    onSettled: (_result, _error, { reviewId }) => published(client, reviewId),
  });
}

/** Resolves a thread on the host, or opens it again. */
export function useSetForgeResolved() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.DiscussionDto, Failure, { reviewId: string; discussionId: string; resolved: boolean }>({
    mutationFn: async ({ discussionId, resolved }) =>
      unwrapApiResult(await api.gitReviewSetForgeResolved(discussionId, resolved)),
    onSettled: (_result, _error, { reviewId }) => published(client, reviewId),
  });
}

/** Comments on the change request as a whole. */
export function usePostTimelineComment() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.TimelineItemDto, Failure, { reviewId: string; body: string }>({
    mutationFn: async ({ reviewId, body }) => unwrapApiResult(await api.gitReviewPostTimelineComment(reviewId, body)),
    onSettled: (_result, _error, { reviewId }) => published(client, reviewId),
  });
}
