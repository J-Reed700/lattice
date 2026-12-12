import { TextSelect, X } from 'lucide-react';

import { describeLines, selectionLabel } from '../model/chatFocus';
import { useReviewViewStore } from '../stores/reviewViewStore';

/**
 * The lines picked in a column, shown above the composer of the review's
 * thread. They go out with the next turn as the focus; removing the chip
 * clears them from the column too.
 */
export function ReviewSelectionChip() {
  const selection = useReviewViewStore((state) => state.selection);
  const setSelection = useReviewViewStore((state) => state.setSelection);
  if (!selection) return null;

  return (
    <div className="flex flex-wrap items-center gap-1.5 px-4 pt-3" aria-label="Lines sent with this message">
      <span className="inline-flex h-6 min-w-0 max-w-full items-center gap-1 rounded-md bg-[hsl(var(--accent)/0.1)] pl-1.5 pr-1 text-xs text-[hsl(var(--text-secondary))]">
        <TextSelect className="h-3 w-3 shrink-0 opacity-70" strokeWidth={1.75} aria-hidden="true" />
        <span className="truncate tabular-nums" title={`${selection.path}, ${describeLines(selection)} (${selection.side})`}>
          {selectionLabel(selection)}
        </span>
        <button
          type="button"
          onClick={() => setSelection(null)}
          aria-label="Stop sending these lines"
          className="pressable inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-sm text-[hsl(var(--text-tertiary))] transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.08)] hover:text-[hsl(var(--text-primary))]"
        >
          <X className="h-3 w-3" strokeWidth={2} />
        </button>
      </span>
    </div>
  );
}
