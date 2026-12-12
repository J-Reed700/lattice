/**
 * The questions the editor asks the person: a file changed on disk under their
 * edit, or they are about to leave with work unsaved. A question is asked from
 * anywhere (a hook, a store action) and answered by the dialogs mounted once at
 * the app root, so it is a promise that settles when they choose. Several can
 * be open at once (saving from the unsaved-work question can meet a conflict);
 * the newest is the one shown.
 */

import { create } from 'zustand';

/** What the person chose when a file changed under their edit. */
export type ConflictChoice =
  | { kind: 'keep-mine' }
  | { kind: 'save-merged'; text: string }
  | { kind: 'use-disk' }
  | { kind: 'cancel' };

export type DialogRequest =
  | {
      id: number;
      kind: 'conflict';
      root: string;
      path: string;
      /** The text the person is saving. */
      mine: string;
      /** The file on disk now. */
      disk: { text: string; fingerprint: string };
      resolve: (choice: ConflictChoice) => void;
    }
  | {
      id: number;
      kind: 'unsaved';
      root: string;
      paths: readonly string[];
      resolve: (proceed: boolean) => void;
    };

interface DialogState {
  requests: readonly DialogRequest[];
  open: (request: DialogRequest) => void;
  close: (id: number) => void;
}

export const useDialogStore = create<DialogState>((set) => ({
  requests: [],
  open: (request) => set((state) => ({ requests: [...state.requests, request] })),
  close: (id) => set((state) => ({ requests: state.requests.filter((request) => request.id !== id) })),
}));

let nextId = 0;

/** Asks what to do about a file that changed on disk under the text being saved. */
export function askConflict(
  question: { root: string; path: string; mine: string; disk: { text: string; fingerprint: string } },
): Promise<ConflictChoice> {
  return new Promise((resolve) => {
    nextId += 1;
    useDialogStore.getState().open({ id: nextId, kind: 'conflict', ...question, resolve });
  });
}

/**
 * Asks before work is lost, when any of `paths` has unsaved changes: resolves
 * `true` when it is fine to go on (the work was saved, or the person chose to
 * discard it, or there was none), `false` when they chose to stay.
 */
export function askUnsaved(root: string, paths: readonly string[], hasUnsaved: (path: string) => boolean): Promise<boolean> {
  const unsaved = paths.filter(hasUnsaved);
  if (unsaved.length === 0) return Promise.resolve(true);
  return new Promise((resolve) => {
    nextId += 1;
    useDialogStore.getState().open({ id: nextId, kind: 'unsaved', root, paths: unsaved, resolve });
  });
}
