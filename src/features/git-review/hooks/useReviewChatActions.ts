import { createContext, useContext } from 'react';

import type { AskFocus } from '../model/chatFocus';
import type { HandoffScope } from '../model/handoff';

/**
 * What the page can do with the review's chat, for the parts of it that do not
 * hold the chat: the review menu sends comments, a discussion may send its own,
 * the toolbar starts an AI pass. The page provides it; outside a page there is
 * nothing to hand a review to, so the hook answers `null` and those controls
 * leave themselves out.
 */
export interface ReviewChatActions {
  /**
   * Puts the comments in the composer of the review's chat, with the chat open,
   * and marks them sent once the message that carries them is. The reader sees
   * the text before it goes.
   */
  sendToChat: (scope: HandoffScope) => Promise<void>;
  /** Composes the AI pass for the files the filter shows and sends it in the review's chat. */
  reviewWithAi: () => Promise<void>;
  /** Opens the chat with the lines as its chip and the composer ready to type in. */
  askChat: (focus: AskFocus) => void;
  /** A text is being composed: a second request would only duplicate it. */
  busy: boolean;
}

export const ReviewChatActionsContext = createContext<ReviewChatActions | null>(null);

export function useReviewChatActions(): ReviewChatActions | null {
  return useContext(ReviewChatActionsContext);
}
