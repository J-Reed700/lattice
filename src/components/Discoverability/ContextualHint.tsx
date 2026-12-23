import type { ComponentType, ReactNode } from 'react';

import { Lightbulb, X } from 'lucide-react';

import { cn } from '@/lib/utils';

export interface ContextualHintProps {
  children: ReactNode;
  onDismiss: () => void;
  icon?: ComponentType<{
    className?: string;
    strokeWidth?: number;
    'aria-hidden'?: boolean | 'true' | 'false';
  }>;
  className?: string;
}

/**
 * Quiet single-line inline discoverability hint. Renders muted text with a
 * subtle icon and dismiss control; never floats, animates, or competes with
 * the user's material.
 */
export function ContextualHint({
  children,
  onDismiss,
  icon: Icon = Lightbulb,
  className,
}: ContextualHintProps) {
  return (
    <div
      role="note"
      className={cn(
        'flex items-center gap-1.5 text-xs leading-5 text-text-muted',
        className,
      )}
    >
      <Icon className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
      <span className="min-w-0 flex-1">{children}</span>
      <button
        type="button"
        onClick={onDismiss}
        aria-label="Dismiss tip"
        title="Dismiss tip"
        className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-sm text-text-muted transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
      >
        <X className="h-3 w-3" strokeWidth={1.75} aria-hidden="true" />
      </button>
    </div>
  );
}
