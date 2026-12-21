import { ConfirmDialog } from '@/components/ConfirmDialog';

import { plural } from './fileBrowserHelpers';

import type { useLibraryDeletion } from './useLibraryDeletion';

/** The confirmations for deleting one document and for deleting the selection. */
export function LibraryDeleteDialogs({
  deletion,
}: {
  deletion: ReturnType<typeof useLibraryDeletion>;
}) {
  const {
    pendingDeleteDoc,
    setPendingDeleteDoc,
    pendingBulkDelete,
    setPendingBulkDelete,
    bulkDeleteCancelled,
    deleteProgress,
    isDeleting,
    executeBulkDelete,
    executeDelete,
  } = deletion;
  return (
    <>
      <ConfirmDialog
        isOpen={pendingDeleteDoc !== null}
        title="Delete document?"
        message={`Remove "${pendingDeleteDoc?.fileName ?? 'this document'}" from your library and search index?`}
        confirmLabel="Delete"
        cancelLabel="Cancel"
        variant="danger"
        confirmDisabled={isDeleting}
        onConfirm={executeDelete}
        onCancel={() => setPendingDeleteDoc(null)}
      />

      <ConfirmDialog
        isOpen={pendingBulkDelete !== null}
        title="Delete documents?"
        message={isDeleting
          ? `Deleting ${deleteProgress} of ${pendingBulkDelete?.count ?? 0} documents…`
          : `Remove ${plural(pendingBulkDelete?.count ?? 0, 'document')} from your library and search index?`}
        confirmLabel="Delete"
        cancelLabel="Cancel"
        variant="danger"
        confirmDisabled={isDeleting}
        onConfirm={executeBulkDelete}
        allowCancelWhileLoading
        onCancel={() => {
          bulkDeleteCancelled.current = true;
          setPendingBulkDelete(null);
        }}
      />
    </>
  );
}
