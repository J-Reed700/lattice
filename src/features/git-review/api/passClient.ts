import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/**
 * The `git_review` commands of "Review with AI" on a change too large for one
 * chat turn (design §10.9). The backend decides whether the change fits a turn
 * and, when it does not, queues the background pass; nothing is decided here.
 *
 * Kept apart from `client.ts`, which spreads this object into `gitReviewApi`,
 * which is how a hook reaches these through `useApi()`.
 */
export const gitReviewPassApi = {
  /**
   * Asks for a review with AI of the files `filter` shows. The answer says
   * whether the change fits one turn (nothing was started: send the composed
   * message) or a pass was queued for `conversationId`'s chat and follows on
   * `jobs://status`. `verify` (on when left out) has each draft checked by a
   * second model call before it is written.
   */
  gitReviewStartAiPass: (
    reviewId: string,
    filter: Wire.FilterDto,
    conversationId: string,
    verify?: boolean,
  ): Promise<ApiResult<Wire.AiPassDto>> =>
    apiCall('git_review_start_ai_pass', { reviewId, filter, conversationId, verify: verify ?? null }),

  /** Cancels a background review. What it has drafted stays. */
  gitReviewCancelAiPass: (jobId: string): Promise<ApiResult<null>> => apiCall('git_review_cancel_ai_pass', { jobId }),
};
