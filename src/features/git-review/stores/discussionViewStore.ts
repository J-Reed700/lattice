/**
 * UI state of the discussions in the columns, and only that: whether resolved
 * ones are hidden, which are folded, where the composer is open and which
 * discussion the keys act on. The discussions themselves belong to the
 * backend and live in React Query (design §12.7).
 *
 * "Hide resolved" is a preference and survives a restart, under
 * `review.discussions`; the rest belongs to the session. It is kept here, not
 * with the view's own store, because the columns read it from far apart (the
 * toolbar's switch, every column's blocks) and need nothing else from it.
 */

import { create } from 'zustand';
import { persist } from 'zustand/middleware';

import { sameSelection } from '../model/anchors';

import type { LineSelection } from './reviewViewStore';

export const DISCUSSION_VIEW_STORAGE_KEY = 'review.discussions';

export interface DiscussionViewState {
  // Persisted.
  hideResolved: boolean;
  toggleHideResolved: () => void;
  // Session only.
  /** A discussion the reader folded (`false`) or unfolded (`true`), by id. Without an entry, a resolved discussion is folded. */
  folds: Record<string, boolean>;
  setFold: (id: string, open: boolean) => void;
  /** Columns whose "Outdated" band is open, by path. */
  bands: Record<string, boolean>;
  setBand: (path: string, open: boolean) => void;
  /** The lines a new discussion is being written on. One composer is open at a time, and never together with the question box. */
  composer: LineSelection | null;
  /** The composer opens with the lines as a suggested replacement already in it. */
  composerSuggests: boolean;
  openComposer: (target: LineSelection, suggest?: boolean) => void;
  closeComposer: () => void;
  /** The lines a tangent is being asked about: the question box is open on them (design §12.12). It and the composer take each other's place. */
  asking: LineSelection | null;
  /** What has been typed in the question box, kept here so it survives the column scrolling away or the map. */
  askDraft: string;
  setAskDraft: (question: string) => void;
  openAsk: (target: LineSelection) => void;
  closeAsk: () => void;
  /** The tangent that was just asked or walked to: its card takes the focus. */
  focusedTangent: string | null;
  setFocusedTangent: (id: string | null) => void;
  /** The discussion `a`, `d` and `n`/`p` start from: the last one walked to or worked in. */
  focusedDiscussion: string | null;
  setFocusedDiscussion: (id: string | null) => void;
  /** A block to scroll to, asked for by a key and cleared by the column that did it. */
  reveal: string | null;
  requestReveal: (key: string) => void;
  clearReveal: (key: string) => void;
  /** Forgets what belongs to the review just left. */
  resetSession: () => void;
}

const SESSION = {
  folds: {} as Record<string, boolean>,
  bands: {} as Record<string, boolean>,
  composer: null as LineSelection | null,
  composerSuggests: false,
  asking: null as LineSelection | null,
  askDraft: '',
  focusedTangent: null as string | null,
  focusedDiscussion: null as string | null,
  reveal: null as string | null,
};

export const useDiscussionViewStore = create<DiscussionViewState>()(
  persist(
    (set) => ({
      hideResolved: false,
      ...SESSION,

      toggleHideResolved: () => set((state) => ({ hideResolved: !state.hideResolved })),
      setFold: (id, open) => set((state) => (state.folds[id] === open ? state : { folds: { ...state.folds, [id]: open } })),
      setBand: (path, open) => set((state) => (state.bands[path] === open ? state : { bands: { ...state.bands, [path]: open } })),
      // The box and the composer both float against the same lines: opening one puts the other away.
      openComposer: (composer, suggest = false) => set({ composer, composerSuggests: suggest, asking: null }),
      closeComposer: () => set({ composer: null, composerSuggests: false }),
      // Asked again on the same lines, the question typed so far stays; other lines start it afresh.
      openAsk: (asking) =>
        set((state) => ({
          asking,
          composer: null,
          composerSuggests: false,
          askDraft: sameSelection(state.asking, asking) ? state.askDraft : '',
        })),
      closeAsk: () => set({ asking: null, askDraft: '' }),
      setAskDraft: (askDraft) => set({ askDraft }),
      setFocusedTangent: (focusedTangent) => set({ focusedTangent }),
      setFocusedDiscussion: (focusedDiscussion) => set({ focusedDiscussion }),
      requestReveal: (reveal) => set({ reveal }),
      clearReveal: (key) => set((state) => (state.reveal === key ? { reveal: null } : state)),
      resetSession: () => set({ ...SESSION }),
    }),
    {
      name: DISCUSSION_VIEW_STORAGE_KEY,
      version: 1,
      partialize: (state) => ({ hideResolved: state.hideResolved }),
      // Storage is read as untrusted on every launch: only a boolean is taken from it.
      merge: (stored, current) => ({
        ...current,
        hideResolved:
          typeof (stored as { hideResolved?: unknown } | null)?.hideResolved === 'boolean'
            ? (stored as { hideResolved: boolean }).hideResolved
            : current.hideResolved,
      }),
    },
  ),
);
