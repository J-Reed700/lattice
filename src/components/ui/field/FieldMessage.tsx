import type { ReactNode } from 'react';

import { cn } from '@/lib/utils';

export function FieldLabel({
  htmlFor,
  children,
  className,
}: {
  htmlFor: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <label
      htmlFor={htmlFor}
      className={cn('mb-1.5 block text-xs font-medium text-text-secondary', className)}
    >
      {children}
    </label>
  );
}

export function FieldError({
  id,
  children,
  className,
}: {
  id?: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <p
      id={id}
      className={cn('mt-1.5 flex items-start gap-1 text-xs text-danger-fg', className)}
      role="alert"
    >
      <svg
        className="mt-0.5 h-3.5 w-3.5 shrink-0"
        fill="currentColor"
        viewBox="0 0 20 20"
        aria-hidden="true"
      >
        <path
          fillRule="evenodd"
          d="M18 10a8 8 0 11-16 0 8 8 0 0116 0zm-7 4a1 1 0 11-2 0 1 1 0 012 0zm-1-9a1 1 0 00-1 1v4a1 1 0 102 0V6a1 1 0 00-1-1z"
          clipRule="evenodd"
        />
      </svg>
      <span>{children}</span>
    </p>
  );
}

export function FieldHelper({
  id,
  children,
  className,
}: {
  id?: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <p id={id} className={cn('text-xs text-text-secondary', className)}>
      {children}
    </p>
  );
}

export function CharCount({
  charCount,
  maxLength,
  className,
}: {
  charCount: number;
  maxLength: number;
  className?: string;
}) {
  return (
    <p
      className={cn(
        'ml-auto text-xs tabular-nums',
        charCount >= maxLength
          ? 'text-danger-fg'
          : charCount > maxLength * 0.9
            ? 'text-warning-fg'
            : 'text-text-secondary',
        className,
      )}
    >
      {charCount} / {maxLength}
    </p>
  );
}

export function FieldFooter({
  helperText,
  helperId,
  error,
  showCharCount,
  maxLength,
  charCount,
}: {
  helperText?: string;
  helperId?: string;
  error?: string;
  showCharCount?: boolean;
  maxLength?: number;
  charCount: number;
}) {
  const showHelper = Boolean(helperText && !error);
  const showCount = Boolean(showCharCount && maxLength);
  if (!showHelper && !showCount) return null;

  return (
    <div className="mt-1.5 flex items-center justify-between gap-2">
      {showHelper && <FieldHelper id={helperId}>{helperText}</FieldHelper>}
      {showCount && maxLength !== undefined && (
        <CharCount charCount={charCount} maxLength={maxLength} />
      )}
    </div>
  );
}
