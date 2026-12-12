import { bufferKey, useBufferStore } from '../stores/bufferStore';
import { askUnsaved } from '../stores/dialogStore';

/** Whether `path` under `root` has unsaved work, now. */
const hasUnsaved = (root: string, path: string) =>
  useBufferStore.getState().buffers[bufferKey(root, path)]?.draft != null;

/**
 * Asks before work is lost: names the files of `paths` that have unsaved work and
 * offers to save them, discard them or stay. Resolves `true` when it is fine to go
 * on (saved, discarded, or nothing to lose), `false` when the person chose to stay
 * or a save did not go through. For code that is not a component, such as a store
 * action that changes the folder or the file.
 */
export function confirmLeaving(root: string, paths: readonly string[]): Promise<boolean> {
  return askUnsaved(root, paths, (path) => hasUnsaved(root, path));
}

/** `confirmLeaving`, for a component: call it before a change that would drop the work. */
export function useUnsavedGuard(): (root: string, paths: readonly string[]) => Promise<boolean> {
  return confirmLeaving;
}
