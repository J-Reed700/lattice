import { ConfirmDialog } from '@/components/ConfirmDialog';

interface StopSyncDialogProps {
  isOpen: boolean;
  confirmLabel: string;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Asks before a change to the connection that ends a running sync. */
export function StopSyncDialog({ isOpen, confirmLabel, onConfirm, onCancel }: StopSyncDialogProps) {
  return (
    <ConfirmDialog
      isOpen={isOpen}
      onCancel={onCancel}
      onConfirm={onConfirm}
      variant="warning"
      title="Stop the sync?"
      message="Lattice is still copying documents and memories from your Hub, and this change stops it. What has already been copied stays on this device."
      confirmLabel={confirmLabel}
    />
  );
}
