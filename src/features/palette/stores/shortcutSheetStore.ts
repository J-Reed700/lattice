import { create } from 'zustand';

/** One line of the shortcuts sheet. */
export interface SheetShortcut {
  keys: string[];
  /** Other ways to press the same thing, each shown after "or". */
  alternatives?: string[][];
  description: string;
}

/** A titled group of lines on the shortcuts sheet. */
export interface SheetGroup {
  /** Stable and namespaced, as a palette command's is. Registering again replaces. */
  id: string;
  title: string;
  shortcuts: SheetShortcut[];
}

interface ShortcutSheetState {
  groups: Map<string, SheetGroup>;
  register: (group: SheetGroup) => () => void;
}

/**
 * The groups that surfaces add to the shortcuts sheet while they are on
 * screen, the way they add verbs to the command palette. The sheet names no
 * surface: a surface whose keys only work on its own page lists them here
 * for as long as it is mounted.
 *
 * This is UI-only state; the backend does not read it.
 */
export const useShortcutSheetStore = create<ShortcutSheetState>((set) => ({
  groups: new Map(),
  register: (group) => {
    set((state) => ({ groups: new Map(state.groups).set(group.id, group) }));
    return () =>
      set((state) => {
        // A newer registration under the same id is not this one's to remove.
        if (state.groups.get(group.id) !== group) return state;
        const next = new Map(state.groups);
        next.delete(group.id);
        return { groups: next };
      });
  },
}));
