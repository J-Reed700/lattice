import type * as Wire from '@/lib/bindings';
import { clearDraft } from '@/shared/drafts/drafts';

import { CommentComposer } from './CommentComposer';
import { useAddDiscussion } from '../api/discussions';
import { useQueueNewComment } from '../hooks/useQueueNewComment';
import { selectionToAnchor } from '../model/anchors';
import { anchorLabel } from '../model/discussions';

import type { LineSelection } from '../stores/reviewViewStore';

export interface NewDiscussionProps {
  reviewId: string;
  /** The round the lines are of: what the discussion is anchored to. */
  snapshotId: string;
  /** The lines the discussion starts on. */
  target: LineSelection;
  /** The name the file had before a rename or copy: its base lines are anchored under it. */
  oldPath?: string | null;
  /** Their text, which a suggestion starts from. */
  quoted: readonly string[];
  /** Opens with the lines as a suggested replacement, to be edited. */
  suggest?: boolean;
  /** The discussion was posted. */
  onPosted: (discussion: Wire.DiscussionDto) => void;
  onCancel: () => void;
}

/** Where unsent text for a discussion on these lines waits. */
export const newDiscussionDraftKey = (reviewId: string, { path, side, startLine, lineCount }: LineSelection): string =>
  `git-review:comment:${reviewId}:${path}:${side}:${startLine}:${lineCount}`;

/**
 * A discussion being started on some lines (design §12.4): the composer, in
 * the place the discussion will be, with what it is about said above it.
 */
export function NewDiscussion({ reviewId, snapshotId, target, oldPath = null, quoted, suggest = false, onPosted, onCancel }: NewDiscussionProps) {
  const add = useAddDiscussion();
  // In a review linked to a change request, a new thread goes into the review being built (design §11.2).
  const queue = useQueueNewComment(reviewId);
  const key = newDiscussionDraftKey(reviewId, target);
  return (
    <section
      aria-label={`New discussion on ${anchorLabel({ side: target.side, startLine: target.startLine, lineCount: target.lineCount })}`}
      className="flex flex-col gap-1.5 rounded-md border border-accent bg-surface p-2 text-left shadow-sm"
    >
      <p className="text-xs text-text-secondary">
        Comment on {anchorLabel({ side: target.side, startLine: target.startLine, lineCount: target.lineCount })}
      </p>
      <CommentComposer
        mode="new"
        label="Comment"
        draftKey={key}
        initial={suggest ? { suggestion: quoted.join('\n') } : undefined}
        quoted={quoted}
        submitting={add.isPending}
        error={add.error?.message ?? null}
        onSubmit={({ kind, body, suggestion }) =>
          add.mutate(
            { reviewId, anchor: selectionToAnchor(snapshotId, target, oldPath), kind, body, suggestion },
            {
              onSuccess: (discussion) => {
                clearDraft(key);
                void queue?.(discussion);
                onPosted(discussion);
              },
            },
          )
        }
        onCancel={() => {
          clearDraft(key);
          add.reset();
          onCancel();
        }}
      />
    </section>
  );
}
