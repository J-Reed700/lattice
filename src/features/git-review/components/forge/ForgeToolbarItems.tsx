import { ScrollText } from 'lucide-react';

import { Button } from '@/components/ui/button';

import { useLinkedReview } from './ForgeReviewContext';
import { SyncStatus } from './SyncStatus';
import { shortcutFor } from '../../model/keymap';
import { useForgeViewStore } from '../../stores/forgeViewStore';

export interface ForgeToolbarItemsProps {
  /** "New commits · Refresh" was chosen. */
  onRefresh: () => void;
  refreshing: boolean;
  /** Which cluster to render when split across toolbar left/right groups. */
  part?: 'all' | 'status' | 'overview';
}

/**
 * What a linked review adds to the toolbar's first row (design §12.5,
 * §12.11): which change request it is, where syncing stands, and the switch
 * that shows or hides the Overview. Nothing for a review of local changes.
 */
export function ForgeToolbarItems({ onRefresh, refreshing, part = 'all' }: ForgeToolbarItemsProps) {
  const linked = useLinkedReview();
  const overview = useForgeViewStore((state) => state.overview);
  const setOverview = useForgeViewStore((state) => state.setOverview);
  if (!linked) return null;
  const { labels, summary } = linked;
  const key = shortcutFor('overview');
  const shown = overview !== 'hidden';
  return (
    <>
      {part !== 'overview' && (
        <>
          <span
            className="flex shrink-0 items-center gap-1 text-xs font-medium text-text-secondary"
            title={`${labels.nounTitle} ${summary.reference}: ${summary.title}`}
          >
            <labels.Icon aria-hidden="true" className="h-3.5 w-3.5" />
            {summary.reference}
          </span>
          <SyncStatus onRefresh={onRefresh} refreshing={refreshing} />
        </>
      )}
      {part !== 'status' && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          aria-pressed={shown}
          title={`Show or hide the overview${key ? ` (${key})` : ''}`}
          onClick={() => setOverview(shown ? 'hidden' : 'pinned')}
        >
          <ScrollText aria-hidden="true" />
          Overview
        </Button>
      )}
    </>
  );
}
