import { useEffect, useState } from 'react';

import { RefreshCw, TriangleAlert } from 'lucide-react';

import { useForgeSyncState, useLinkedReview } from './ForgeReviewContext';
import { describeSync } from '../../model/forge';
import { whenAgo } from '../../model/format';

/** How often "Synced 20 s ago" is read again. */
const TICK_MS = 15_000;

/** The time a retry is due, as a clock reads it: "14:02". */
const clock = (at: number): string => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

export interface SyncStatusProps {
  /** The reader chose "Refresh" in "New commits · Refresh". */
  onRefresh: () => void;
  refreshing?: boolean;
}

/**
 * Where syncing with the code host stands (design §12.11), in the toolbar:
 * "Synced 20 s ago", "Reading from <host>", "New commits · Refresh", or "Rate
 * limited · retrying at 14:02". Nothing in a review that is not linked.
 */
export function SyncStatus({ onRefresh, refreshing = false }: SyncStatusProps) {
  const linked = useLinkedReview();
  const sync = useForgeSyncState();
  const [, setNow] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setNow((tick) => tick + 1), TICK_MS);
    return () => clearInterval(timer);
  }, []);
  if (!linked || !sync) return null;

  const { status, headMoved } = sync;
  const reading = linked.source === 'forge' ? `Reading from ${linked.labels.host}` : null;
  const found = status.state === 'synced' ? describeSync(status.outcome) : null;

  let text: string | null = null;
  let title: string | undefined;
  if (status.state === 'syncing') {
    text = 'Syncing…';
  } else if (status.state === 'failed') {
    text = status.rateLimited ? `Rate limited · retrying at ${clock(status.retryAt)}` : `Couldn't sync · retrying at ${clock(status.retryAt)}`;
    title = status.message;
  } else if (status.state === 'synced') {
    text = `Synced ${whenAgo(status.at).toLowerCase()}`;
    title = found ?? 'Nothing new';
  }

  return (
    <p className="flex min-w-0 shrink-0 items-center gap-1.5 text-xs text-text-muted" role="status">
      {reading && <span>{reading}</span>}
      {reading && text && <span aria-hidden="true">·</span>}
      {text && (
        <span title={title} className="flex items-center gap-1">
          {status.state === 'failed' && <TriangleAlert aria-hidden="true" className="h-3 w-3 text-warning-fg" />}
          {text}
        </span>
      )}
      {headMoved && (
        <>
          <span aria-hidden="true">·</span>
          <button
            type="button"
            disabled={refreshing}
            onClick={onRefresh}
            className="flex items-center gap-1 rounded-sm font-medium text-warning-fg underline-offset-4 hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
          >
            <RefreshCw aria-hidden="true" className="h-3 w-3" />
            New commits · Refresh
          </button>
        </>
      )}
    </p>
  );
}
