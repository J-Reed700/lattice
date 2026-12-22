import { useState } from 'react';

import { ConfirmDialog } from './ConfirmDialog';

interface DiscardGuardOptions {
  /** Whether the form's dialog is open. */
  open: boolean;
  /** Whether closing now would lose something. */
  dirty: boolean;
  onClose: () => void;
}

/**
 * Keeps a form in a dialog from being thrown away by accident. Unchanged, it
 * closes like any dialog. Changed, a click outside does nothing, and Esc or the
 * X asks first. The form's own Cancel should call `onClose` itself.
 */
export function useDiscardGuard({ open, dirty, onClose }: DiscardGuardOptions) {
  const [asking, setAsking] = useState(false);
  // A save that lands while the question is up closes the form: the question goes too.
  if (asking && !open) setAsking(false);

  return {
    /** For the form's `Dialog`. */
    onOpenChange: (next: boolean) => {
      if (next) return;
      if (dirty) setAsking(true);
      else onClose();
    },
    /** For the form's `DialogContent`. */
    onInteractOutside: (event: Event) => {
      if (dirty) event.preventDefault();
    },
    /** Render beside the form's `Dialog`. */
    confirmDialog: (
      <ConfirmDialog
        isOpen={asking}
        variant="warning"
        title="Discard what you typed?"
        message="Your changes have not been saved."
        confirmLabel="Discard"
        cancelLabel="Keep editing"
        onConfirm={onClose}
        onCancel={() => setAsking(false)}
      />
    ),
  };
}
