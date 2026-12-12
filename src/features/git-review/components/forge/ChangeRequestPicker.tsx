import { useState } from 'react';

import { NavigationTabs } from '@/components/ui/NavigationTabs';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useChangeRequests, type ChangeRequestQuery } from '../../api/forge';
import { describeState, displayName } from '../../model/forge';
import { forgeLabels } from '../../model/forgeLabels';
import { whenAgo } from '../../model/format';

type Slice = 'requested' | 'mine' | 'open';

const SLICES: ReadonlyArray<{ id: Slice; label: string }> = [
  { id: 'requested', label: 'Requested from you' },
  { id: 'mine', label: 'Yours' },
  { id: 'open', label: 'All open' },
];

const QUERIES: Record<Slice, ChangeRequestQuery> = {
  requested: { reviewRequested: true, mine: false, open: true, text: null },
  mine: { reviewRequested: false, mine: true, open: true, text: null },
  open: { reviewRequested: false, mine: false, open: true, text: null },
};

export interface ChangeRequestPickerProps {
  project: Wire.ForgeProjectDto;
  /** Disables the rows while one is being opened. */
  disabled?: boolean;
  onPick: (summary: Wire.ChangeRequestSummaryDto) => void;
}

/**
 * A project's change requests to pick from (design §12.9): those you were
 * asked to review, those you opened, and every open one. The list is what the
 * host answered, newest activity first.
 */
export function ChangeRequestPicker({ project, disabled = false, onPick }: ChangeRequestPickerProps) {
  const [slice, setSlice] = useState<Slice>('requested');
  const list = useChangeRequests(project, QUERIES[slice]);
  const labels = forgeLabels(project.kind);

  return (
    <div className="flex flex-col gap-2">
      <NavigationTabs<Slice>
        label={`Which ${labels.nounPlural} to list`}
        appearance="segmented"
        value={slice}
        options={SLICES}
        onValueChange={setSlice}
      />
      {list.isPending && <p className="text-xs text-text-muted">Asking {labels.host}…</p>}
      {list.isError && (
        <p role="alert" className="text-xs text-danger-fg">
          {list.error.message}
        </p>
      )}
      {list.data?.length === 0 && (
        <p className="text-xs text-text-muted">
          {slice === 'requested' ? `Nobody has asked you to review a ${labels.noun} here.` : `No open ${labels.nounPlural}.`}
        </p>
      )}
      {list.data && list.data.length > 0 && (
        <ul aria-label={`Open ${labels.nounPlural}`} className="flex max-h-56 flex-col overflow-y-auto rounded-md border border-border-subtle">
          {list.data.map((summary) => {
            const state = describeState(summary.state);
            return (
              <li key={summary.reference} className="border-b border-border-subtle last:border-b-0">
                <button
                  type="button"
                  disabled={disabled}
                  onClick={() => onPick(summary)}
                  className={cn(
                    'flex w-full flex-col gap-0.5 px-2.5 py-1.5 text-left hover:bg-surface-raised focus-visible:bg-surface-raised focus-visible:outline-hidden',
                    'disabled:opacity-50',
                  )}
                >
                  <span className="flex items-baseline gap-1.5 text-ui text-text-primary">
                    <span className="shrink-0 tabular-nums text-text-muted">{summary.reference}</span>
                    <span className="min-w-0 truncate">{summary.title}</span>
                  </span>
                  <span className="text-xs text-text-muted">
                    {displayName(summary.author)} · {state.label.toLowerCase()} · {whenAgo(summary.updatedAt)}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
