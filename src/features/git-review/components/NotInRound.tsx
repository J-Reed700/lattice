import { useState } from 'react';

import { FileX } from 'lucide-react';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { DiscussionWidget } from './DiscussionWidget';
import { commentCount, excerpt, isResolved } from '../model/discussions';

export interface NotInRoundProps {
  reviewId: string;
  /** The review's discussions whose file is not in the round, in the order they are listed. */
  discussions: readonly Wire.DiscussionDto[];
}

/** One discussion of a file the round no longer has: its path as it was and its opening words, opening in a popover. */
function Row({ discussion, reviewId }: { discussion: Wire.DiscussionDto; reviewId: string }) {
  const [open, setOpen] = useState(false);
  const { path } = discussion.anchor;
  const slash = path.lastIndexOf('/');
  const name = path.slice(slash + 1);
  const directory = slash > 0 ? path.slice(0, slash) : '';
  const [first] = discussion.comments;
  const label = `${path}, ${commentCount(discussion)}, not in this round`;
  return (
    <li>
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <button
            type="button"
            aria-label={label}
            title={path}
            className={cn(
              'flex w-full flex-col gap-0.5 px-2.5 py-1.5 text-left text-ui text-text-secondary transition-colors duration-fast',
              'hover:bg-[hsl(var(--text-primary)/0.05)] hover:text-text-primary',
              'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
              'aria-expanded:bg-accent-muted aria-expanded:text-text-primary',
            )}
          >
            <span className="flex min-w-0 items-center gap-2">
              <FileX aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-text-muted" />
              <span className={cn('min-w-0 flex-1 truncate', isResolved(discussion) && 'text-text-muted')}>
                {name}
                {directory !== '' && <span className="ml-1.5 text-xs text-text-muted">{directory}</span>}
              </span>
              <span aria-hidden="true" className="shrink-0 text-xs tabular-nums text-text-muted">
                {discussion.comments.length}
              </span>
            </span>
            {first && <span className="truncate pl-[22px] text-xs text-text-muted">{excerpt(first.body, 60)}</span>}
          </button>
        </PopoverTrigger>
        <PopoverContent side="right" align="start" aria-label={`Discussion on ${path}`} className="max-h-[70vh] w-[26rem] max-w-[90vw] overflow-y-auto p-2">
          {/* Fold is leaving: there is no column to fold it into. */}
          <DiscussionWidget
            discussion={discussion}
            reviewId={reviewId}
            folded={false}
            focused={false}
            onToggleFold={() => setOpen(false)}
            onFocusDiscussion={() => undefined}
          />
        </PopoverContent>
      </Popover>
    </li>
  );
}

/**
 * Discussions on a file that is not in the round (design §7.1): there is no
 * column for them, so they are listed here under the path the file had. Each
 * opens as a whole discussion, which can be read, resolved, replied to, and
 * have its comments deleted.
 */
export function NotInRound({ reviewId, discussions }: NotInRoundProps) {
  if (discussions.length === 0) return null;
  return (
    <section aria-label="Not in this round" className="shrink-0 border-t border-border-subtle py-1.5">
      <h3 className="flex items-center justify-between px-2.5 pb-1 text-xs font-medium text-text-secondary">
        Not in this round
        <span className="tabular-nums text-text-muted">{discussions.length}</span>
      </h3>
      <ul className="max-h-64 overflow-y-auto">
        {discussions.map((discussion) => (
          <Row key={discussion.id} discussion={discussion} reviewId={reviewId} />
        ))}
      </ul>
    </section>
  );
}
