import { RotateCcw } from 'lucide-react';

/** A failed request's message, with a retry of the same request when one is safe. */
export function RetryAlert({ message, retry, onDismiss, disabled = false, className = '' }: {
  message: string;
  retry?: { label: string; run: () => void };
  onDismiss?: () => void;
  disabled?: boolean;
  className?: string;
}) {
  return <div role="alert" className={`flex flex-wrap items-center justify-between gap-3 rounded-xl border border-danger/30 bg-danger-muted px-4 py-3 text-sm text-danger-fg ${className}`}>
    <span className="min-w-0 wrap-break-word">{message}</span>
    {(retry || onDismiss) && (
      <div className="flex flex-wrap items-center gap-3">
        {retry && <button type="button" disabled={disabled} onClick={retry.run} className="inline-flex items-center gap-1 text-xs font-semibold underline"><RotateCcw size={12} /> {retry.label}</button>}
        {onDismiss && <button type="button" disabled={disabled} onClick={onDismiss} className="text-xs font-semibold underline">Dismiss</button>}
      </div>
    )}
  </div>;
}
