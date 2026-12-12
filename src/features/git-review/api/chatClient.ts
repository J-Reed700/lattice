import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

import type { HandoffScope } from '../model/handoff';

/**
 * The `git_review` commands the chat column uses (design §9.2, §10): binding
 * a conversation to a review, and the texts that leave a review for a chat or
 * an agent. The backend composes every one of them; nothing is formatted here.
 *
 * Kept apart from `client.ts` so the two stay small. `client.ts` spreads this
 * object into `gitReviewApi`, which is how a hook reaches these through `useApi()`.
 */
export const gitReviewChatApi = {
  /** Files a conversation under a review, so its turns read the review. The folder is bound first, as Explorer binds it. */
  gitReviewBindConversation: (conversationId: string, reviewId: string): Promise<ApiResult<null>> =>
    apiCall('git_review_bind_conversation', { conversationId, reviewId }),

  /** The text "Send to chat" puts in the composer, and the comments it carries. */
  gitReviewComposeHandoff: (reviewId: string, scope: HandoffScope): Promise<ApiResult<Wire.HandoffDto>> =>
    apiCall('git_review_compose_handoff', { reviewId, scope }),

  /** Records that the comments went in a message: they leave "unsent". */
  gitReviewMarkSent: (commentIds: string[]): Promise<ApiResult<null>> =>
    apiCall('git_review_mark_sent', { commentIds }),

  /** The message "Review with AI" sends: the files the filter shows, the comment kinds and what to do. */
  gitReviewComposeAiPass: (reviewId: string, filter: Wire.FilterDto): Promise<ApiResult<string>> =>
    apiCall('git_review_compose_ai_pass', { reviewId, filter }),

  /** The handoff's format with a title and the comparison, for pasting into any other agent. */
  gitReviewExportMarkdown: (reviewId: string, scope: HandoffScope): Promise<ApiResult<string>> =>
    apiCall('git_review_export_markdown', { reviewId, scope }),
};
