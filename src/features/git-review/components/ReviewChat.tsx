import { useRef } from 'react';

import { BoundChatColumn } from '@/features/chat';

import { ReviewChatDrafts } from './ReviewChatDrafts';
import { ReviewChatPass } from './ReviewChatPass';
import { ReviewSelectionChip } from './ReviewSelectionChip';
import { useComposerFocus } from '../hooks/useComposerFocus';
import { defaultLensLabel, isSingleDocumentReview } from '../model/contentKind';

import type { DomainComparisonSpecDto, ReviewLensDto } from '../api/reviewTypes';
import type { ReviewThreads } from '../hooks/useReviewThread';

export interface ReviewChatProps {
  reviewId: string;
  threads: ReviewThreads;
  /** Counts up each time the composer should take the cursor. */
  focusRequest: number;
  /** Optional comparison spec for domain-appropriate empty chat prompt copy. */
  comparison?: DomainComparisonSpecDto;
  /** Optional active lens shown subtly in the composer when non-auto. */
  lens?: ReviewLensDto;
  expanded?: boolean;
  onToggleExpand?: () => void;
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
  comparison,
  lens,
  expanded = false,
  onToggleExpand,
}: ReviewChatProps) {
  const host = useRef<HTMLDivElement>(null);
  useComposerFocus(host, focusRequest);

  const emptyNote =
    comparison && isSingleDocumentReview(comparison)
      ? 'Ask about this document, or select lines to focus.'
      : 'Ask about these changes, or select lines to focus.';
  const showLensChip = lens !== undefined && lens.kind !== 'auto';

  return (
    <BoundChatColumn
      ref={host}
      threads={threads}
      listHeading="Threads in this review"
      openingLabel="Opening this review’s thread…"
      emptyNote={emptyNote}
      composerNotice={
        threads.activeId ? (
          <>
            <ReviewChatPass reviewId={reviewId} />
            <ReviewChatDrafts reviewId={reviewId} conversationId={threads.activeId} />
          </>
        ) : undefined
      }
      composerChips={
        showLensChip ? (
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="inline-flex items-center rounded-full border border-border-subtle bg-surface px-2 py-0.5 text-[11px] font-medium text-text-secondary">
              Lens: {defaultLensLabel(lens)}
            </span>
            <ReviewSelectionChip />
          </div>
        ) : (
          <ReviewSelectionChip />
        )
      }
      expanded={expanded}
      onToggleExpand={onToggleExpand}
    />
  );
}
