import { Eye, EyeOff } from 'lucide-react';

import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { cn } from '@/lib/utils';

/**
 * One persisted reading preference shared by Chat, Explorer, tangents and
 * Learning Studio. It changes presentation only; evidence remains saved and
 * immediately reappears when the user turns it back on.
 */
export function CitationVisibilityToggle({ className, compact = false }: { className?: string; compact?: boolean }) {
  const visible = useCitationDisplayStore((state) => state.visible);
  const setVisible = useCitationDisplayStore((state) => state.setVisible);

  const nextLabel = visible ? 'Hide citations' : 'Show citations';
  return (
    <button
      type="button"
      aria-pressed={!visible}
      aria-label={nextLabel}
      title={visible ? 'Clean reading: hide citations and evidence highlights' : 'Show citations and evidence highlights'}
      onClick={() => setVisible(!visible)}
      className={cn(
        'pressable inline-flex h-7 shrink-0 items-center whitespace-nowrap rounded-md border border-transparent text-xs font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
        compact ? 'w-7 justify-center px-0' : 'gap-1.5 px-2.5',
        !visible && 'border-accent/30 bg-accent-muted text-accent hover:bg-accent-muted hover:text-accent',
        className,
      )}
    >
      {visible ? <EyeOff className="h-3.5 w-3.5" aria-hidden="true" /> : <Eye className="h-3.5 w-3.5" aria-hidden="true" />}
      <span className={compact ? 'sr-only' : undefined}>{nextLabel}</span>
    </button>
  );
}
