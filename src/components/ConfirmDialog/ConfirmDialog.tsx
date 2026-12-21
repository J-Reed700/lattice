/**
 * ConfirmDialog Component
 *
 * Purpose: Request user confirmation before destructive/irreversible actions
 *
 * Use cases:
 * - Delete files/folders
 * - Clear data
 * - Reset settings
 * - Cancel operations
 *
 * Features:
 * - Multiple severity levels (danger, warning, info)
 * - Keyboard shortcuts (Enter=confirm, Esc=cancel)
 * - Focus management
 * - Loading state during async operations
 *
 * States: Idle, Loading (during async confirm)
 * Accessibility: Focus trap, ARIA dialog, keyboard navigation
 */

import { useEffect, useEffectEvent, useRef, useState } from 'react';

import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { handleAsyncEvent, voidAsync } from '@/utils/promiseHandlers';
import { sanitizeFileName } from '@/utils/sanitize';

import { ButtonLoading } from '../LoadingState';

export interface ConfirmDialogProps {
  /** Dialog open state */
  isOpen: boolean;

  /** Dialog title */
  title: string;

  /** Confirmation message/question */
  message: string;

  /** Severity level */
  variant?: 'danger' | 'warning' | 'info';

  /** Confirm button label */
  confirmLabel?: string;

  /** Cancel button label */
  cancelLabel?: string;

  /** Callback when confirmed */
  onConfirm: () => void | Promise<void>;

  /** Callback when cancelled */
  onCancel: () => void;

  /** Require typing confirmation text */
  requireConfirmation?: string;

  /** Additional details/explanation */
  details?: string;

  /** Disable confirm button */
  confirmDisabled?: boolean;
  /** Allow stopping a multi-step operation while its current step finishes. */
  allowCancelWhileLoading?: boolean;
}

export function ConfirmDialog({
  isOpen,
  title,
  message,
  variant = 'info',
  confirmLabel = 'Confirm',
  cancelLabel = 'Cancel',
  onConfirm,
  onCancel,
  requireConfirmation,
  details,
  confirmDisabled = false,
  allowCancelWhileLoading = false,
}: ConfirmDialogProps) {
  const [isLoading, setIsLoading] = useState(false);
  const [confirmText, setConfirmText] = useState('');
  const [error, setError] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const confirmButtonRef = useRef<HTMLButtonElement>(null);
  const cancelButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (isOpen) {
      setConfirmText(''); // Reset confirmation text
      setError(null);
    }
  }, [isOpen]);

  const handleConfirm = async () => {
    if (pendingRef.current || confirmDisabled || (requireConfirmation && confirmText !== requireConfirmation)) return;
    pendingRef.current = true;
    setError(null);
    setIsLoading(true);
    try {
      await onConfirm();
      onCancel(); // Close dialog after successful confirmation
    } catch (err) {
      console.error('Error during confirmation:', err);
      setError(err instanceof Error ? err.message : 'The operation failed. Please try again.');
    } finally {
      pendingRef.current = false;
      setIsLoading(false);
    }
  };

  const canConfirm =
    !confirmDisabled &&
    !isLoading &&
    (!requireConfirmation || confirmText === requireConfirmation);

  // Keyboard shortcuts
  const handleKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (e.defaultPrevented) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      if (!pendingRef.current || allowCancelWhileLoading) onCancel();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      // Cmd/Ctrl+Enter to confirm
      e.preventDefault();
      if (canConfirm) {
        voidAsync(() => handleConfirm())();
      }
    }
  });

  useEffect(() => {
    if (!isOpen) return;
    const listener = (e: KeyboardEvent) => handleKeyDown(e);
    window.addEventListener('keydown', listener);
    return () => window.removeEventListener('keydown', listener);
  }, [isOpen]);

  const confirmButtonClass =
    variant === 'danger'
      ? 'bg-danger text-accent-fg shadow-action hover:opacity-90'
      : variant === 'warning'
        ? 'bg-warning text-accent-fg shadow-action hover:opacity-90'
        : 'bg-action text-action-fg shadow-action hover:bg-action-hover';

  return (
    <Dialog
      open={isOpen}
      onOpenChange={(open) => { if (!open && (!pendingRef.current || allowCancelWhileLoading)) onCancel(); }}
    >
      <DialogContent
        hideClose
        className="block w-full max-w-sm rounded-2xl border border-border-default bg-surface-overlay p-5 shadow-lg"
        // Focus the cancel button by default (safer).
        onOpenAutoFocus={(event) => { event.preventDefault(); cancelButtonRef.current?.focus(); }}
        // Handle Escape inside the dialog and stop React portal bubbling so
        // Escape only dismisses this dialog, never a parent dock or card.
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return;
          event.preventDefault();
          event.stopPropagation();
          if (!pendingRef.current || allowCancelWhileLoading) onCancel();
        }}
        onEscapeKeyDown={(event) => event.preventDefault()}
      >
        <DialogTitle asChild>
          <h2 className="font-sans text-base font-semibold tracking-[-0.015em] text-text-primary">{title}</h2>
        </DialogTitle>
        <DialogDescription asChild>
          <p className="mt-2 text-sm text-text-secondary">{message}</p>
        </DialogDescription>
        {error && <p role="alert" className="mt-2 text-sm text-danger-fg">{error}</p>}
        {details && <p className="mt-1 text-xs text-text-muted">{details}</p>}

        {requireConfirmation && (
          <div className="mt-4">
            <label htmlFor="confirm-text" className="block text-xs text-text-secondary">
              Type <span className="font-mono text-text-primary">{requireConfirmation}</span> to confirm
            </label>
            <input
              id="confirm-text"
              type="text"
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              className="mt-1.5 h-8 w-full rounded-sm border border-border-default bg-bg px-2.5 text-sm text-text-primary outline-hidden transition-colors duration-fast focus:border-accent"
              placeholder={requireConfirmation}
              disabled={isLoading}
              autoComplete="off"
            />
          </div>
        )}

        <div className="mt-6 flex items-center justify-end gap-2">
          <button
            ref={cancelButtonRef}
            type="button"
            onClick={onCancel}
            disabled={isLoading && !allowCancelWhileLoading}
            className="inline-flex h-8 items-center rounded-md px-3 text-sm text-text-secondary transition-colors duration-fast hover:bg-surface hover:text-text-primary disabled:cursor-not-allowed disabled:opacity-50"
          >
            {cancelLabel}
          </button>
          <button
            ref={confirmButtonRef}
            type="button"
            onClick={handleAsyncEvent(handleConfirm)}
            disabled={!canConfirm}
            className={`inline-flex h-8 items-center gap-2 rounded-md px-3 text-sm font-medium transition-colors duration-fast disabled:cursor-not-allowed disabled:opacity-50 ${confirmButtonClass}`}
          >
            {isLoading ? (
              <ButtonLoading>{confirmLabel}</ButtonLoading>
            ) : (
              <>
                {confirmLabel}
                {!requireConfirmation && <kbd className="font-mono text-xxs font-normal">⌘↵</kbd>}
              </>
            )}
          </button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

/**
 * Preset confirmation dialogs for common actions
 */

export function DeleteFileDialog({
  isOpen,
  fileName,
  onConfirm,
  onCancel,
}: {
  isOpen: boolean;
  fileName: string;
  onConfirm: () => void | Promise<void>;
  onCancel: () => void;
}) {
  return (
    <ConfirmDialog
      isOpen={isOpen}
      variant="danger"
      title="Delete file?"
      message={`Are you sure you want to delete "${sanitizeFileName(fileName)}"? This action cannot be undone.`}
      confirmLabel="Delete"
      onConfirm={onConfirm}
      onCancel={onCancel}
    />
  );
}

export function ClearDataDialog({
  isOpen,
  dataType,
  onConfirm,
  onCancel,
}: {
  isOpen: boolean;
  dataType: string;
  onConfirm: () => void | Promise<void>;
  onCancel: () => void;
}) {
  return (
    <ConfirmDialog
      isOpen={isOpen}
      variant="warning"
      title={`Clear ${dataType}?`}
      message={`This will permanently delete all ${dataType}. This action cannot be undone.`}
      confirmLabel="Clear"
      onConfirm={onConfirm}
      onCancel={onCancel}
      requireConfirmation="CLEAR"
    />
  );
}

export function ResetSettingsDialog({
  isOpen,
  onConfirm,
  onCancel,
}: {
  isOpen: boolean;
  onConfirm: () => void | Promise<void>;
  onCancel: () => void;
}) {
  return (
    <ConfirmDialog
      isOpen={isOpen}
      variant="warning"
      title="Reset all settings?"
      message="This will restore all settings to their default values. Your documents will not be affected."
      details="You may need to restart the application for all changes to take effect."
      confirmLabel="Reset"
      onConfirm={onConfirm}
      onCancel={onCancel}
    />
  );
}
