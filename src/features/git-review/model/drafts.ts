import type * as Wire from '@/lib/bindings';

/**
 * The comments the model drafted in one conversation that still wait for the
 * reader: written by the assistant, not yet posted, during that chat. The
 * columns draw them; the chat only says that they are there (design §12.6).
 */
export function draftsFromChat(discussions: readonly Wire.DiscussionDto[], conversationId: string): string[] {
  return discussions.flatMap((discussion) =>
    discussion.comments
      .filter(
        (comment) =>
          comment.author === 'assistant' && comment.status === 'draft' && comment.conversationId === conversationId,
      )
      .map((comment) => comment.id),
  );
}

/** "1 draft from this chat", "3 drafts from this chat". */
export const describeDrafts = (count: number): string => `${count} ${count === 1 ? 'draft' : 'drafts'} from this chat`;
