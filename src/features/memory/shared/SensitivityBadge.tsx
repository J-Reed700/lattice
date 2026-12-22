import { Globe, Lock, Shield, ShieldAlert } from 'lucide-react';

import {
  normalizeSensitivity,
  SENSITIVITY_META,
} from '@/features/memory/model/formatters';
import { cn } from '@/lib/utils';

interface SensitivityBadgeProps {
  sensitivity: string | null | undefined;
  compact?: boolean;
  className?: string;
}

export function SensitivityBadge({
  sensitivity,
  compact = false,
  className,
}: SensitivityBadgeProps) {
  const level = normalizeSensitivity(sensitivity);
  const meta = SENSITIVITY_META[level];
  const Icon =
    level === 'restricted'
      ? Lock
      : level === 'sensitive'
        ? ShieldAlert
        : level === 'public'
          ? Globe
          : Shield;

  return (
    <span
      title={`${meta.label}: ${meta.description}`}
      className={cn(
        'inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-xxs font-medium',
        meta.toneClass,
        className,
      )}
    >
      <Icon className="h-3 w-3 shrink-0" strokeWidth={1.75} aria-hidden="true" />
      <span className={compact ? 'sr-only' : undefined}>{meta.shortLabel}</span>
    </span>
  );
}
