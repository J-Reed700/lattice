import { cn } from '@/lib/utils';

import { statusLabel, statusLetter, type ChangeStatus } from '../model/filter';

const TONES: Record<string, string> = {
  added: 'bg-success-muted text-success-fg',
  modified: 'bg-warning-muted text-warning-fg',
  deleted: 'bg-danger-muted text-danger-fg',
  renamed: 'bg-accent-muted text-accent',
  copied: 'bg-accent-muted text-accent',
};

/** How a file changed, as a letter on a tinted tile: the letter says it when the tint can't. */
export function StatusBadge({ status, className }: { status: ChangeStatus; className?: string }) {
  return (
    <span
      role="img"
      aria-label={statusLabel(status)}
      title={statusLabel(status)}
      className={cn(
        'inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] font-mono text-[10px] font-semibold leading-none',
        TONES[status] ?? 'bg-surface-sunken text-text-secondary',
        className,
      )}
    >
      {statusLetter(status)}
    </span>
  );
}
