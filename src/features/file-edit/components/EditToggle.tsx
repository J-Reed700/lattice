import { Pencil } from 'lucide-react';

const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');
const MOD = isMac ? '⌘' : 'Ctrl+';

export interface EditToggleProps {
  editing: boolean;
  onToggle: () => void;
  /** Why the file cannot be edited; shown on hover, and the toggle is off while it is given. */
  disabledReason?: string | null;
  /** The file has unsaved changes: a dot says so. */
  dirty?: boolean;
}

/** The switch between reading a file and editing it (⌘E). */
export function EditToggle({ editing, onToggle, disabledReason = null, dirty = false }: EditToggleProps) {
  const disabled = Boolean(disabledReason);
  // The wrapper carries the tooltip: a disabled button gets no pointer events.
  const tooltip = disabledReason ?? `${editing ? 'Stop editing' : 'Edit this file'} (${MOD}E)`;
  return (
    <span title={tooltip} className="inline-flex shrink-0">
      <button
        type="button"
        aria-pressed={editing}
        aria-description={disabledReason ?? undefined}
        disabled={disabled}
        onClick={onToggle}
        className={`inline-flex h-7 items-center gap-1.5 rounded-md border px-2.5 text-xs font-medium transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-40 ${
          editing
            ? 'border-accent/35 bg-accent-muted text-accent'
            : 'border-transparent text-text-secondary hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary'
        }`}
      >
        <Pencil className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
        Edit
        {dirty && (
          <span role="img" aria-label="Unsaved changes" className="h-1.5 w-1.5 rounded-full bg-accent" />
        )}
      </button>
    </span>
  );
}
