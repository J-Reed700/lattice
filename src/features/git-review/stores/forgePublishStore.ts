/**
 * Whether the "Submit review" dialog is open, and only that. The toolbar's
 * button and the `⌘⇧↵` key open it from different places; the comments it
 * lists belong to the backend and live in React Query (design §12.7). It
 * belongs to the session: a dialog is never open at launch.
 */

import { create } from 'zustand';

export interface ForgePublishState {
  submitOpen: boolean;
  setSubmitOpen: (open: boolean) => void;
}

export const useForgePublishStore = create<ForgePublishState>()((set) => ({
  submitOpen: false,
  setSubmitOpen: (submitOpen) => set({ submitOpen }),
}));
