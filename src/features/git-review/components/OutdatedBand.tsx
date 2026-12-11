import { ChevronDown, ChevronRight } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

import { DiscussionWidget } from './DiscussionWidget';
import { isOpen } from '../model/discussions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';

export interface OutdatedBandProps {
  reviewId: string;
  /** The column's discussions whose lines changed in a later round. */
  discussions: readonly Wire.DiscussionDto[];
  open: boolean;
  onToggle: () => void;
}

/**
 * The discussions of a column whose lines no longer read as they did (design
 * §4.4, §7.1), folded at the top of the column. They are kept, with the lines
 * they were written on quoted, and can still be resolved and replied to.
 */
export function OutdatedBand({ reviewId, discussions, open, onToggle }: OutdatedBandProps) {
  const folds = useDiscussionViewStore((state) => state.folds);
  const focusedDiscussion = useDiscussionViewStore((state) => state.focusedDiscussion);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setFocusedDiscussion = useDiscussionViewStore((state) => state.setFocusedDiscussion);
  if (discussions.length === 0) return null;
  const Chevron = open ? ChevronDown : ChevronRight;
  return (
    <section aria-label="Outdated discussions" className="shrink-0 border-b border-border-subtle bg-warning-muted/20">
      <button
        type="button"
        aria-expanded={open}
        className="flex h-8 w-full items-center gap-1.5 px-3 text-left text-xs font-medium text-text-secondary hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
        onClick={onToggle}
      >
        <Chevron aria-hidden="true" className="h-3.5 w-3.5" />
        Outdated ({discussions.length})
      </button>
      {open && (
        <div className="flex max-h-72 flex-col gap-2 overflow-y-auto px-3 pb-2">
          {discussions.map((discussion) => {
            const unfolded = isOpen(folds, discussion);
            return (
              <DiscussionWidget
                key={discussion.id}
                discussion={discussion}
                reviewId={reviewId}
                folded={!unfolded}
                focused={focusedDiscussion === discussion.id}
                onToggleFold={() => setFold(discussion.id, !unfolded)}
                onFocusDiscussion={() => setFocusedDiscussion(discussion.id)}
              />
            );
          })}
        </div>
      )}
    </section>
  );
}
