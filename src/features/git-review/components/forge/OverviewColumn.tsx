import type { ReactNode, Ref } from 'react';

import { ChevronsLeft, RefreshCw } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { ChangeRequestHeader } from './ChangeRequestHeader';
import { ForgeDescription } from './ForgeDescription';
import { useForgeSyncState, useLinkedReview } from './ForgeReviewContext';
import { ForgeTimeline } from './ForgeTimeline';
import { TimelineComposer } from './TimelineComposer';
import { useTimeline } from '../../api/forge';
import { shortcutFor } from '../../model/keymap';
import { OVERVIEW_PX, useForgeViewStore } from '../../stores/forgeViewStore';

export interface OverviewColumnProps {
  review: Wire.GitReviewDto;
  /** The column, for the key that moves focus to it. */
  ref?: Ref<HTMLElement>;
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="border-b border-border-subtle">
      <h3 className="px-3 pt-3 text-[11px] font-semibold uppercase tracking-wide text-text-muted">{title}</h3>
      {children}
    </section>
  );
}

/**
 * The linked change request, read the way its files are (design §12.11): its
 * header, its description and its conversation, beside the code columns. It
 * can be folded to a 36 px strip or hidden from the toolbar, and `o` moves to
 * it and back. Everything in it is what the backend last read from the host.
 */
export function OverviewColumn({ review, ref }: OverviewColumnProps) {
  const linked = useLinkedReview();
  const sync = useForgeSyncState();
  const state = useForgeViewStore((store) => store.overview);
  const setOverview = useForgeViewStore((store) => store.setOverview);
  const timeline = useTimeline(review.id, linked !== null && state === 'pinned');
  if (!linked || state === 'hidden') return null;
  const { labels, changeRequest, problem } = linked;
  const key = shortcutFor('overview');

  if (state === 'collapsed') {
    return (
      <section
        ref={ref}
        tabIndex={-1}
        aria-label="Overview, folded"
        data-review-overview=""
        className="flex h-full w-9 shrink-0 flex-col items-center border-r border-border-subtle bg-surface py-2"
      >
        <button
          type="button"
          aria-label={`Show the overview of ${labels.noun} ${linked.summary.reference}`}
          title={key ? `Show the overview (${key})` : 'Show the overview'}
          onClick={() => setOverview('pinned')}
          className="flex flex-1 flex-col items-center gap-2 rounded-sm text-xs text-text-secondary hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <labels.Icon aria-hidden="true" className="h-3.5 w-3.5" />
          <span className="font-medium [writing-mode:vertical-rl]">Overview · {linked.summary.reference}</span>
        </button>
      </section>
    );
  }

  const syncing = sync?.status.state === 'syncing';
  return (
    <section
      ref={ref}
      tabIndex={-1}
      aria-label="Overview"
      data-review-overview=""
      style={{ width: OVERVIEW_PX }}
      className="flex h-full shrink-0 flex-col border-r border-border-subtle bg-surface focus-visible:outline-hidden"
    >
      <div className="flex h-9 shrink-0 items-center gap-1 border-b border-border-subtle bg-surface px-2">
        <span className="flex-1 truncate text-xs font-medium text-text-secondary">Overview</span>
        <Button type="button" size="sm" variant="ghost" disabled={syncing || !sync} onClick={() => void sync?.syncNow()}>
          <RefreshCw aria-hidden="true" className={cn(syncing && 'animate-spin')} />
          {syncing ? 'Syncing…' : 'Sync now'}
        </Button>
        <IconButton label="Fold the overview" onClick={() => setOverview('collapsed')}>
          <ChevronsLeft />
        </IconButton>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {changeRequest ? (
          <>
            <ChangeRequestHeader changeRequest={changeRequest} labels={labels} totals={review} />
            <Section title="Description">
              <ForgeDescription reviewId={review.id} markdown={changeRequest.descriptionMd} webUrl={changeRequest.webUrl} />
            </Section>
            <Section title="Conversation">
              {timeline.isError && (
                <p role="alert" className="px-3 py-2 text-xs text-danger-fg">
                  The conversation couldn&apos;t be read: {timeline.error.message}
                </p>
              )}
              {timeline.data && <ForgeTimeline items={timeline.data.items} truncated={timeline.data.truncated} labels={labels} webUrl={changeRequest.webUrl} />}
              {timeline.isPending && <p className="px-3 py-2 text-xs text-text-muted">Reading the conversation…</p>}
              <TimelineComposer reviewId={review.id} />
            </Section>
          </>
        ) : problem ? (
          <p role="alert" className="px-3 py-4 text-xs text-danger-fg">
            The {labels.noun} couldn&apos;t be read: {problem}
          </p>
        ) : (
          <p role="status" className="px-3 py-4 text-xs text-text-muted">
            Reading the {labels.noun}…
          </p>
        )}
      </div>
    </section>
  );
}
