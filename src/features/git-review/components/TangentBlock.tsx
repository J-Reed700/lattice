import { useEffect } from 'react';

import { ChevronRight, GitBranch } from 'lucide-react';

import { CodeTangentCard, type CodeTangent } from '@/features/code-tangents';

import { anchorLabel } from '../model/discussions';
import { plural } from '../model/format';

import type { Side } from '../model/anchors';

export interface TangentBlockProps {
  tangent: CodeTangent;
  side: Side;
  open: boolean;
  /** The question was just asked: the card takes the focus when it appears, once. */
  focus: boolean;
  onFocused: () => void;
  onToggle: () => void;
}

/**
 * A tangent under the lines it is about (design §12.12). Folded it is one line
 * like a folded discussion; open it is the tangent's own conversation, compact
 * enough to sit between the lines, with its follow-up box and the way to the
 * dock. Which of the two is the reader's, kept with the discussions' folds.
 */
export function TangentBlock({ tangent, side, open, focus, onFocused, onToggle }: TangentBlockProps) {
  const place = anchorLabel({ side, startLine: tangent.anchor.startLine, lineCount: tangent.anchor.lineCount });

  // The card has taken the focus it was asked to; a column that mounts again must not take it a second time.
  useEffect(() => {
    if (open && focus) onFocused();
  }, [focus, onFocused, open]);

  if (open) {
    return (
      <div data-tangent={tangent.id} className="review-tangent min-w-0 max-w-full">
        <CodeTangentCard tangent={tangent} onClose={onToggle} autoFocus={focus} embedded />
      </div>
    );
  }

  return (
    <article
      aria-label={`Tangent on ${place}, folded`}
      data-tangent={tangent.id}
      className="review-tangent review-tangent--folded flex min-w-0 items-center gap-2 text-xs"
    >
      <button
        type="button"
        aria-expanded={false}
        aria-label={`Show the tangent on ${place}`}
        className="flex h-5 w-5 shrink-0 items-center justify-center rounded-sm text-text-muted hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        onClick={onToggle}
      >
        <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" />
      </button>
      <GitBranch aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-accent" />
      <span className="shrink-0 text-text-secondary">{place}</span>
      <span className="min-w-0 flex-1 truncate text-text-muted">
        {tangent.title}
        {tangent.replies > 0 && ` · ${plural(tangent.replies, 'reply', 'replies')}`}
      </span>
    </article>
  );
}
