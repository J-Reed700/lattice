import { useRef } from 'react';

import { BoundChatColumn, DEFAULT_CHAT_EXPAND_STAGE, type ChatExpandStage } from '@/features/chat';

import { ReviewChatDrafts } from './ReviewChatDrafts';
import { ReviewChatPass } from './ReviewChatPass';
import { ReviewSelectionChip } from './ReviewSelectionChip';
import { useComposerFocus } from '../hooks/useComposerFocus';

import type { ReviewThreads } from '../hooks/useReviewThread';

export interface ReviewChatProps {
  reviewId: string;
  threads: ReviewThreads;
  /** Counts up each time the composer should take the cursor. */
  focusRequest: number;
  expandStage?: ChatExpandStage;
  onCycleExpand?: () => void;
}

/**
 * The chat column (design §12.6): this review's threads and the ordinary chat,
 * `ExplorerChat`'s shape. The chat sees the diff, the column in focus and the
 * lines picked, which the chip above the composer shows; the drafts it writes
 * appear in the columns, and a line above the composer says that they wait. A
 * background review in progress has a line there too.
 */
export function ReviewChat({
  reviewId,
  threads,
  focusRequest,
  expandStage = DEFAULT_CHAT_EXPAND_STAGE,
  onCycleExpand,
}: ReviewChatProps) {
  const host = useRef<HTMLDivElement>(null);
  useComposerFocus(host, focusRequest);

  return (
    <BoundChatColumn
      ref={host}
      threads={threads}
      listHeading="Threads in this review"
      openingLabel="Opening this review’s thread…"
      composerNotice={
        threads.activeId ? (
          <>
            <ReviewChatPass reviewId={reviewId} />
            <ReviewChatDrafts reviewId={reviewId} conversationId={threads.activeId} />
          </>
        ) : undefined
      }
      composerChips={<ReviewSelectionChip />}
      expandStage={expandStage}
      onCycleExpand={onCycleExpand}
    />
  );
}
