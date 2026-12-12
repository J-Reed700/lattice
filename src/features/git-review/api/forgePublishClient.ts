import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/**
 * The `git_review` commands that write to a code host (design §11.7,
 * §11.10). Every one is the direct result of something the person did in the
 * page: nothing here runs on its own, and the model has no way to call them.
 * The backend fetches the change request again before each write and refuses
 * one whose head moved. Kept apart from `forgeClient.ts` (what only reads) and
 * spread into `client.ts` like the others.
 */
export const gitReviewForgePublishApi = {
  /** Keeps comments to Lattice (`local`) or gathers them into the review being built (`pending`). */
  gitReviewSetPublishMode: (commentIds: string[], mode: Wire.PublishModeDto): Promise<ApiResult<null>> =>
    apiCall('git_review_set_publish_mode', { commentIds, mode }),

  /** Posts one comment to the host now. `asFile` posts a comment whose lines can't be placed as one on its file. */
  gitReviewCommentNow: (commentId: string, asFile = false): Promise<ApiResult<Wire.CommentDto>> =>
    apiCall('git_review_comment_now', { commentId, asFile }),

  /**
   * Publishes every pending comment with a summary and a verdict, as one review. The comments in `fileCommentIds`
   * go as comments on their files, which is how one whose lines are gone can still be said.
   */
  gitReviewSubmitForgeReview: (
    reviewId: string,
    body: string,
    verdict: Wire.ReviewVerdictDto,
    fileCommentIds: readonly string[] = [],
  ): Promise<ApiResult<Wire.SubmitOutcomeDto>> =>
    apiCall('git_review_submit_forge_review', { reviewId, body, verdict, fileCommentIds: [...fileCommentIds] }),

  /** Resolves or reopens a thread on the host. */
  gitReviewSetForgeResolved: (discussionId: string, resolved: boolean): Promise<ApiResult<Wire.DiscussionDto>> =>
    apiCall('git_review_set_forge_resolved', { discussionId, resolved }),

  /** Comments on the change request as a whole. */
  gitReviewPostTimelineComment: (reviewId: string, body: string): Promise<ApiResult<Wire.TimelineItemDto>> =>
    apiCall('git_review_post_timeline_comment', { reviewId, body }),
};
