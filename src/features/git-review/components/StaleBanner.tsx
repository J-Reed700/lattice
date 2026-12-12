import { RefreshCw } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { shortcutFor } from '../model/keymap';
import { describeStaleness } from '../model/staleness';

export interface StaleBannerProps {
  review: Wire.GitReviewDto;
  onRefresh: () => void;
  /** A refresh is under way. */
  refreshing?: boolean;
  /** What is said in place of "What you are reading stays as it is until you refresh." */
  note?: string;
  className?: string;
}

/**
 * "Head moved · 2 new commits · Refresh" (design §4.3): the one thing the
 * page does when the repository changes under a round. The round on screen
 * stays as it is until the reader asks for the next one.
 */
export function StaleBanner({ review, onRefresh, refreshing = false, note, className }: StaleBannerProps) {
  const reason = describeStaleness(review.staleness);
  if (reason === null) return null;
  const key = shortcutFor('refresh');
  return (
    <div
      role="status"
      aria-label="This round is out of date"
      className={cn(
        'flex shrink-0 items-center gap-3 border-b border-border-subtle bg-warning-muted/40 px-3 py-1.5 text-ui text-text-primary',
        className,
      )}
    >
      <span className="font-medium">{reason}</span>
      <span className="hidden min-w-0 truncate text-xs text-text-secondary sm:inline">
        {note ?? 'What you are reading stays as it is until you refresh.'}
      </span>
      <span className="flex-1" />
      <Button
        type="button"
        size="sm"
        disabled={refreshing}
        title={key ? `Read the new round (${key})` : 'Read the new round'}
        onClick={onRefresh}
      >
        <RefreshCw aria-hidden="true" className={cn(refreshing && 'animate-spin')} />
        {refreshing ? 'Refreshing…' : 'Refresh'}
      </Button>
    </div>
  );
}
