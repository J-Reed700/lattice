import { useCallback, useEffect } from 'react';

import { dirtyPaths, useFileBuffer, useUnsavedGuard } from '@/features/file-edit';

import { flushPendingEdit, registerUnsavedWork, useExplorerStore } from '../stores/explorerStore';

const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');

/** Whether a key press belongs to a field being typed in or a dialog, which the editor is not. */
const ownedElsewhere = (target: EventTarget | null) =>
  target instanceof Element &&
  target.closest('.cm-editor') === null &&
  Boolean(target.closest('input, textarea, select, [contenteditable="true"], [role="dialog"]'));

/**
 * Edit mode for the file open in the file view: whether it is on for this file,
 * the switch that turns it on and off (also ⌘E), and whether the file has unsaved
 * changes. Turning it off with unsaved changes asks first. `notEditable` is why this
 * file cannot be edited, or null; the mode itself stays on from file to file, and
 * is only in effect for a file that can be edited.
 */
export function useExplorerEditMode(root: string, path: string | null, notEditable: string | null) {
  const wanted = useExplorerStore((state) => state.editing);
  const setEditing = useExplorerStore((state) => state.setEditing);
  const guard = useUnsavedGuard();
  const { dirty } = useFileBuffer(root, path ?? '');
  // The store asks about unsaved edits before it drops the file or the folder; this is what it asks with.
  useEffect(() => registerUnsavedWork({ paths: dirtyPaths, confirm: guard }), [guard]);
  const editing = wanted && path !== null && notEditable === null;

  const toggle = useCallback(() => {
    if (editing && path !== null) {
      flushPendingEdit();
      void guard(root, [path]).then((proceed) => {
        if (proceed) setEditing(false);
      });
    } else if (wanted) {
      // The mode is on from another file, and this one cannot be edited: ⌘E turns it off.
      setEditing(false);
    } else if (path !== null && notEditable === null) {
      setEditing(true);
    }
  }, [editing, guard, notEditable, path, root, setEditing, wanted]);

  // ⌘E (Ctrl+E) turns Edit mode on and off, from anywhere on the page except a field being typed in.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = isMac ? event.metaKey : event.ctrlKey;
      if (!mod || event.altKey || event.shiftKey || event.key.toLowerCase() !== 'e') return;
      if (event.defaultPrevented || ownedElsewhere(event.target)) return;
      event.preventDefault();
      toggle();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [toggle]);

  return { editing, toggle, dirty };
}
