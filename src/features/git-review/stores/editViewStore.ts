/**
 * Edit mode's state, and only that (design §12.13): whether the page is in it,
 * and what happened to the files while it was. It belongs to the session, so
 * nothing here is persisted. The files, the unsaved text and the saves are the
 * shared file-edit feature's; the round and its diffs are the backend's.
 */

import { create } from 'zustand';

export interface EditViewState {
  /** The page is in Edit mode: the columns whose files can be edited are typed in. */
  editing: boolean;
  /** Files saved since Edit began. The round is behind them until the review is refreshed. */
  saved: readonly string[];
  /** Files whose text on disk is not the round's: the disk moved after the round was read. */
  moved: readonly string[];
  /** The page's own way to turn Edit on and off, for the command palette, which is mounted above it. */
  toggler: (() => void) | null;
  begin: () => void;
  end: () => void;
  noteSaved: (path: string) => void;
  /** The round has caught up with what was saved. */
  clearSaved: () => void;
  noteMoved: (path: string, moved: boolean) => void;
  setToggler: (toggler: (() => void) | null) => void;
}

const FRESH = { editing: false, saved: [] as readonly string[], moved: [] as readonly string[] };

export const useEditViewStore = create<EditViewState>()((set) => ({
  ...FRESH,
  toggler: null,
  begin: () => set({ editing: true, saved: [], moved: [] }),
  end: () => set({ ...FRESH }),
  noteSaved: (path) => set((state) => (state.saved.includes(path) ? state : { saved: [...state.saved, path] })),
  clearSaved: () => set((state) => (state.saved.length === 0 ? state : { saved: [] })),
  noteMoved: (path, moved) =>
    set((state) => {
      if (state.moved.includes(path) === moved) return state;
      return { moved: moved ? [...state.moved, path] : state.moved.filter((entry) => entry !== path) };
    }),
  setToggler: (toggler) => set({ toggler }),
}));
