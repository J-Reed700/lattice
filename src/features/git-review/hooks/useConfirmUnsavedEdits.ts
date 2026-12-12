import { useCallback } from 'react';

import { dirtyPaths, useUnsavedGuard } from '@/features/file-edit';

import { flushColumnEdits } from '../stores/editViewStore';

/**
 * Asks about the unsaved edits in `root` before something that would leave them
 * behind (a new comparison, deleting the review): the columns hand over what
 * they hold first, then the files with unsaved work are asked about. Resolves
 * `true` when it is fine to go on, `false` when the person chose to stay.
 */
export function useConfirmUnsavedEdits(root: string | null): () => Promise<boolean> {
  const guard = useUnsavedGuard();
  return useCallback(async () => {
    if (root === null) return true;
    flushColumnEdits();
    const unsaved = dirtyPaths(root);
    return unsaved.length === 0 || guard(root, unsaved);
  }, [guard, root]);
}
