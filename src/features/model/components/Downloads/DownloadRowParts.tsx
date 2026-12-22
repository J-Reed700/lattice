import type { ReactNode } from 'react';

import { ArrowDownToLine, Ban, Check, CircleAlert, Clock3, ListX, Pause, Play, RotateCw, X, type LucideIcon } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { cn } from '@/lib/utils';
import type { DownloadState } from '@/types/downloads';

import { STATE_LABELS } from './downloadFormat';

import type { DownloadVerb } from './downloadActions';

const STATE_ICON: Record<DownloadState, readonly [icon: LucideIcon, tone: string]> = {
  Downloading: [ArrowDownToLine, 'bg-accent-muted text-accent'],
  Pending: [Clock3, 'bg-surface-sunken text-text-tertiary'],
  Paused: [Pause, 'bg-surface-sunken text-text-tertiary'],
  Completed: [Check, 'bg-success-muted text-success-fg'],
  Failed: [CircleAlert, 'bg-danger-muted text-danger-fg'],
  Cancelled: [Ban, 'bg-surface-sunken text-text-muted'],
};

/** What state a row is in, at a glance and to a screen reader. */
export function StateIcon({ state }: { state: DownloadState }) {
  const [Icon, tone] = STATE_ICON[state];
  return (
    <span
      role="img"
      aria-label={STATE_LABELS[state]}
      className={cn('mt-px flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-md', tone)}
    >
      <Icon className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
    </span>
  );
}

const VERB_BUTTON: Record<DownloadVerb, { icon: LucideIcon; tooltip: string; label: (name: string) => string; danger?: boolean }> = {
  pause: { icon: Pause, tooltip: 'Pause', label: (name) => `Pause ${name}` },
  resume: { icon: Play, tooltip: 'Resume', label: (name) => `Resume ${name}` },
  retry: { icon: RotateCw, tooltip: 'Retry', label: (name) => `Retry ${name}` },
  cancel: { icon: X, tooltip: 'Cancel download', label: (name) => `Cancel ${name}`, danger: true },
  // Not a bin: a finished file stays on disk, only the row goes.
  remove: { icon: ListX, tooltip: 'Remove from list', label: (name) => `Remove ${name} from list` },
};

interface RowActionsProps {
  verbs: readonly DownloadVerb[];
  /** Named in each button's label. */
  name: string;
  busy: boolean;
  onAction: (verb: DownloadVerb) => void;
}

export function RowActions({ verbs, name, busy, onAction }: RowActionsProps) {
  return (
    <div className="-my-1 -mr-1.5 flex shrink-0 items-center">
      {verbs.map((verb) => {
        const { icon: Icon, tooltip, label, danger } = VERB_BUTTON[verb];
        return (
          <IconButton
            key={verb}
            label={label(name)}
            tooltip={tooltip}
            disabled={busy}
            onClick={() => onAction(verb)}
            className={danger ? 'hover:bg-danger-muted hover:text-danger-fg' : undefined}
          >
            <Icon strokeWidth={1.75} />
          </IconButton>
        );
      })}
    </div>
  );
}

/** The line under a row's name: what it is doing on the left, how much of it there is on the right. */
export function RowMeta({ parts, amount }: { parts: readonly ReactNode[]; amount?: string | null }) {
  return (
    <div className="mt-1 flex flex-wrap items-baseline justify-between gap-x-3 text-xs tabular-nums text-text-tertiary">
      <span className="flex min-w-0 items-baseline">
        {parts.map((part, index) => (
          <span key={index} className={cn('whitespace-nowrap', index > 0 && "before:mx-1.5 before:content-['·']")}>
            {/* Its own element, so the separator is not part of the text. */}
            <span>{part}</span>
          </span>
        ))}
      </span>
      {amount && <span className="ml-auto shrink-0 whitespace-nowrap">{amount}</span>}
    </div>
  );
}

/** Why a download failed, in the words the backend chose for the reader. */
export function RowError({ error }: { error: string }) {
  return <p className="mt-1.5 wrap-break-word text-xs leading-relaxed text-danger-fg">{error}</p>;
}
