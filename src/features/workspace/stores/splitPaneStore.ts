import { create } from 'zustand';

import {
  clampSplitRatio,
  DEFAULT_SPLIT_RATIO,
  defaultSecondarySurface,
  type WorkspaceSurfaceId,
} from '../model/surfaces';

export const SPLIT_RATIO_STORAGE_KEY = 'lattice.workspace.splitRatio';

function readStoredSplitRatio(): number {
  try {
    if (typeof localStorage === 'undefined') return DEFAULT_SPLIT_RATIO;
    const raw = localStorage.getItem(SPLIT_RATIO_STORAGE_KEY);
    if (raw === null) return DEFAULT_SPLIT_RATIO;
    return clampSplitRatio(Number(raw));
  } catch {
    return DEFAULT_SPLIT_RATIO;
  }
}

function writeStoredSplitRatio(ratio: number): void {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(SPLIT_RATIO_STORAGE_KEY, String(ratio));
  } catch {
    // Preference persistence is best-effort.
  }
}

export interface SplitPaneState {
  secondarySurface: WorkspaceSurfaceId | null;
  splitRatio: number;
  openSplit: (surface: WorkspaceSurfaceId) => void;
  closeSplit: () => void;
  toggleSplit: (primaryPathname: string) => void;
  setSecondarySurface: (surface: WorkspaceSurfaceId) => void;
  setSplitRatio: (ratio: number) => void;
  resetSplitRatio: () => void;
}

export const useSplitPaneStore = create<SplitPaneState>((set, get) => ({
  secondarySurface: null,
  splitRatio: readStoredSplitRatio(),

  openSplit: (surface) => {
    set({ secondarySurface: surface });
  },

  closeSplit: () => {
    set({ secondarySurface: null });
  },

  toggleSplit: (primaryPathname) => {
    if (get().secondarySurface !== null) {
      set({ secondarySurface: null });
      return;
    }
    set({ secondarySurface: defaultSecondarySurface(primaryPathname) });
  },

  setSecondarySurface: (surface) => {
    set({ secondarySurface: surface });
  },

  setSplitRatio: (ratio) => {
    const next = clampSplitRatio(ratio);
    writeStoredSplitRatio(next);
    set({ splitRatio: next });
  },

  resetSplitRatio: () => {
    writeStoredSplitRatio(DEFAULT_SPLIT_RATIO);
    set({ splitRatio: DEFAULT_SPLIT_RATIO });
  },
}));
