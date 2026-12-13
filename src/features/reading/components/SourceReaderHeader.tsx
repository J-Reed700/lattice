import { X, Maximize2, Minimize2, PanelRightClose } from 'lucide-react';

import { DialogClose, DialogTitle } from '@/components/ui/dialog';

const TITLE_CLASS =
  'wrap-break-word font-sans text-base font-semibold leading-snug tracking-[-0.015em] text-text-primary';
const WINDOW_BUTTON_CLASS =
  'inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

interface SourceReaderHeaderProps {
  /** The docked pane has no dialog around it, so its title and close are plain elements. */
  isDocked: boolean;
  title: string;
  meta: string[];
  isFocused: boolean;
  onToggleFocus?: () => void;
  onMinimize?: () => void;
  onClose: () => void;
}

/** The reader's title row: the file name, its details, and the size and close controls. */
export const SourceReaderHeader = ({
  isDocked,
  title,
  meta,
  isFocused,
  onToggleFocus,
  onMinimize,
  onClose,
}: SourceReaderHeaderProps) => (
  <div className="flex shrink-0 items-start justify-between gap-3 border-b border-border-subtle px-5 py-3.5">
    <div className="min-w-0 flex-1">
      {isDocked ? (
        <h2 className={TITLE_CLASS}>{title}</h2>
      ) : (
        <DialogTitle asChild><h2 className={TITLE_CLASS}>{title}</h2></DialogTitle>
      )}
      {meta.length > 0 && (
        <p className="mt-1 text-xs text-[hsl(var(--text-muted))]">
          {meta.join(' · ')}
        </p>
      )}
    </div>

    <div
      role="group"
      aria-label="Reader window controls"
      className="inline-flex shrink-0 items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken/70 p-0.5"
    >
      {onToggleFocus && (
        <button
          type="button"
          className={WINDOW_BUTTON_CLASS}
          aria-label={isFocused ? 'Return to reading pane' : 'Expand reader'}
          title={isFocused ? 'Return to reading pane' : 'Expand reader'}
          onClick={onToggleFocus}
        >
          {isFocused ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
        </button>
      )}
      {onMinimize && (
        <button
          type="button"
          className={WINDOW_BUTTON_CLASS}
          aria-label="Minimize reader"
          title="Minimize reader"
          onClick={onMinimize}
        >
          <PanelRightClose size={15} />
        </button>
      )}
      {isDocked ? (
        <button
          type="button"
          onClick={onClose}
          className={WINDOW_BUTTON_CLASS}
          aria-label="Close"
          title="Close · Esc"
        >
          <X size={16} />
        </button>
      ) : (
        <DialogClose className={WINDOW_BUTTON_CLASS} aria-label="Close" title="Close · Esc">
          <X size={16} />
        </DialogClose>
      )}
    </div>
  </div>
);
