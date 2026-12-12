/**
 * UI state of a linked change request's Overview, and only that: whether its
 * column is shown, folded to a strip or hidden from the toolbar (design
 * §12.11). The change request, its conversation and its threads belong to the
 * backend and live in React Query (design §12.7).
 *
 * The choice is a preference and survives a restart, under `review.forge`.
 */

import { create } from 'zustand';
import { persist } from 'zustand/middleware';

export type OverviewState = 'pinned' | 'collapsed' | 'hidden';

export const FORGE_VIEW_STORAGE_KEY = 'review.forge';
const STATES: readonly OverviewState[] = ['pinned', 'collapsed', 'hidden'];

export const OVERVIEW_PX = 420;

export interface ForgeViewState {
  overview: OverviewState;
  setOverview: (state: OverviewState) => void;
}

export const useForgeViewStore = create<ForgeViewState>()(
  persist(
    (set) => ({
      overview: 'pinned',
      setOverview: (overview) => set({ overview }),
    }),
    {
      name: FORGE_VIEW_STORAGE_KEY,
      version: 1,
      partialize: (state) => ({ overview: state.overview }),
      // Storage is read as untrusted on every launch: only a state this build knows is taken from it.
      merge: (stored, current) => {
        const overview = (stored as { overview?: unknown } | null)?.overview;
        return { ...current, overview: STATES.find((state) => state === overview) ?? current.overview };
      },
    },
  ),
);
