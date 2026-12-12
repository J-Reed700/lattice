import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/**
 * The `git_review` commands the discussion step adds (design §9.2): the
 * discussions and the comments in them, the model's drafts, a file's change
 * between two rounds, and the watch that tells the page the repository moved.
 * Kept apart from `client.ts` so a hook module need not import the client,
 * and spread into it so every method is on the app's API like the others.
 */
export const gitReviewDiscussionsApi = {
  /** The review's discussions, or one file's. Each carries its comments, its quote and whether its lines moved. */
  gitReviewDiscussions: (reviewId: string, path?: string | null): Promise<ApiResult<Wire.DiscussionDto[]>> =>
    apiCall('git_review_discussions', { reviewId, path: path ?? null }),

  /** Starts a discussion on lines of the latest round. */
  gitReviewAddDiscussion: (
    reviewId: string,
    anchor: Wire.AnchorDto,
    kind: Wire.CommentDto['kind'],
    body: string,
    suggestion?: string | null,
  ): Promise<ApiResult<Wire.DiscussionDto>> =>
    apiCall('git_review_add_discussion', { reviewId, anchor, kind, body, suggestion: suggestion ?? null }),

  /** Replies in a discussion. */
  gitReviewAddComment: (
    discussionId: string,
    kind: Wire.CommentDto['kind'],
    body: string,
    suggestion?: string | null,
  ): Promise<ApiResult<Wire.DiscussionDto>> =>
    apiCall('git_review_add_comment', { discussionId, kind, body, suggestion: suggestion ?? null }),

  /**
   * Changes a comment. A kind or a body that is `null` stays as it was, and so does a suggestion with no edit: an
   * edit says whether to keep it, remove it or replace it, since an empty suggestion is a request, not an absence.
   */
  gitReviewEditComment: (
    commentId: string,
    edit: { kind?: Wire.CommentDto['kind'] | null; body?: string | null; suggestion?: Wire.SuggestionEditDto | null },
  ): Promise<ApiResult<Wire.DiscussionDto>> =>
    apiCall('git_review_edit_comment', {
      commentId,
      kind: edit.kind ?? null,
      body: edit.body ?? null,
      suggestion: edit.suggestion ?? null,
    }),

  /** Deletes a comment; the last one in a discussion takes the discussion with it. */
  gitReviewDeleteComment: (commentId: string): Promise<ApiResult<null>> =>
    apiCall('git_review_delete_comment', { commentId }),

  gitReviewSetDiscussionState: (
    discussionId: string,
    state: Wire.DiscussionDto['state'],
  ): Promise<ApiResult<Wire.DiscussionDto>> => apiCall('git_review_set_discussion_state', { discussionId, state }),

  /** Makes the model's drafts the reader's comments. */
  gitReviewAcceptDrafts: (commentIds: string[]): Promise<ApiResult<null>> =>
    apiCall('git_review_accept_drafts', { commentIds }),

  /** Throws the model's drafts away. */
  gitReviewDismissDrafts: (commentIds: string[]): Promise<ApiResult<null>> =>
    apiCall('git_review_dismiss_drafts', { commentIds }),

  /**
   * A file's head in round `fromSequence` against its head now, diffed with the same `options` as a round's own
   * diff, and read past the usual size limit when `extended` says so, as `gitReviewFileDiff` does.
   */
  gitReviewInterdiff: (
    reviewId: string,
    path: string,
    fromSequence: number,
    options: Wire.DiffOptionsDto,
    extended: boolean,
  ): Promise<ApiResult<Wire.FileDiffDto>> =>
    apiCall('git_review_interdiff', { reviewId, path, fromSequence, options, extended }),

  /** Starts watching the review's repository for changes. The page holds one watch at a time. */
  gitReviewWatch: (reviewId: string): Promise<ApiResult<null>> => apiCall('git_review_watch', { reviewId }),

  gitReviewUnwatch: (reviewId: string): Promise<ApiResult<null>> => apiCall('git_review_unwatch', { reviewId }),
};
