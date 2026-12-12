import { folderFocusFor } from '@/features/chat/model/folderThreadHost';
import { reviewFocusFor } from '@/features/chat/model/reviewThreadHost';
import type { Conversation, ToolPreferences } from '@/types/conversation';

/**
 * A turn from a conversation bound to a surface carries what that surface
 * shows. A review's thread carries the review's focus (the column, the lines,
 * the columns on screen) and never the folder's: a review is read through its
 * rounds, and its thread is also bound to the repository's folder, whose open
 * file is not what the reader is looking at. A folder's thread carries the
 * open file and the selected lines, only while the Explorer is on that
 * thread's folder, since the paths are relative to it.
 *
 * A turn sent without preferences (a regenerate from the message menu) keeps
 * the backend's defaults, so only the focus is added.
 */
export function withSurfaceFocus(
  conversation: Conversation | undefined,
  toolPreferences: ToolPreferences | undefined
): ToolPreferences | undefined {
  if (conversation?.reviewId) {
    const focus = reviewFocusFor(conversation.reviewId);
    return focus ? ({ ...toolPreferences, gitReviewFocus: focus } as ToolPreferences) : toolPreferences;
  }
  const root = conversation?.explorerRoot;
  const focus = root ? folderFocusFor(root) : null;
  if (!focus) return toolPreferences;
  // Every switch is optional on the wire.
  return { ...toolPreferences, explorerFocus: focus } as ToolPreferences;
}
