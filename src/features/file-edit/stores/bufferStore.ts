/**
 * Unsaved work, kept outside the editor so a column or a viewer can unmount and
 * come back to it. One buffer per file, named by its folder and path: the
 * fingerprint of the disk version the editor started from, that version's text,
 * and the draft the person has made since. It is client state only; what is on
 * disk is the backend's.
 *
 * Every text here is as CodeMirror holds it (`\n` line breaks), so a draft is the
 * file's text exactly when it equals the base.
 */

import { create } from 'zustand';

import { toEditorText } from '../model/lineText';

export interface BufferEntry {
  root: string;
  path: string;
  /** The version of the file on disk the editor started from. */
  baseFingerprint: string;
  baseText: string;
  /** The editor's text once it differs from the base; `null` while it matches. */
  draft: string | null;
  /** Counts the times the text under an editor was replaced from outside it. An editor that sees it move starts again from `draft ?? baseText`. */
  epoch: number;
  /** When it was last used, to put the oldest clean ones away first. */
  touched: number;
}

/** A disk version, as it is taken into a buffer. */
export interface DiskVersion {
  text: string;
  fingerprint: string;
}

/** Clean buffers kept for files not being edited now; a dirty one is never dropped. */
const MAX_CLEAN_BUFFERS = 64;

export const bufferKey = (root: string, path: string) => `${root}\u0000${path}`;

interface BufferState {
  buffers: Readonly<Record<string, BufferEntry>>;
  /** Files being saved now, by buffer key. */
  saving: Readonly<Record<string, true>>;

  /**
   * Begins editing from a disk version. A file with a draft keeps it, against
   * the version it was made from, and so does a save that finds the disk has
   * moved; a clean one takes the version it is given.
   */
  start: (root: string, path: string, version: DiskVersion) => void;
  /** The editor's text now. Taken in the editor's own line breaks, whatever it is given. */
  change: (root: string, path: string, text: string) => void;
  /** Drops the draft; the editor starts again from the base. */
  discard: (root: string, path: string) => void;
  /** `text` was written, and is now the disk version `fingerprint`. A draft made since stays. */
  saved: (root: string, path: string, version: DiskVersion) => void;
  /** Takes `version` as the file, and as what the editors show: the person chose the disk's text, or a merge of both. */
  adopt: (root: string, path: string, version: DiskVersion) => void;
  setSaving: (root: string, path: string, saving: boolean) => void;
}

let clock = 0;
const tick = () => {
  clock += 1;
  return clock;
};

/** The buffers, with the oldest clean ones dropped once there are more than are worth keeping. */
function trimmed(buffers: Record<string, BufferEntry>): Record<string, BufferEntry> {
  const clean = Object.entries(buffers).filter(([, buffer]) => buffer.draft === null);
  if (clean.length <= MAX_CLEAN_BUFFERS) return buffers;
  const oldest = clean.sort(([, a], [, b]) => a.touched - b.touched).slice(0, clean.length - MAX_CLEAN_BUFFERS);
  const next = { ...buffers };
  for (const [key] of oldest) delete next[key];
  return next;
}

export const useBufferStore = create<BufferState>((set, get) => ({
  buffers: {},
  saving: {},

  start: (root, path, version) => {
    const key = bufferKey(root, path);
    const existing = get().buffers[key];
    if ((existing?.draft ?? null) !== null) return;
    const baseText = toEditorText(version.text);
    if (existing?.baseFingerprint === version.fingerprint && existing.baseText === baseText) return;
    set((state) => ({
      buffers: trimmed({
        ...state.buffers,
        [key]: {
          root,
          path,
          baseFingerprint: version.fingerprint,
          baseText,
          draft: null,
          epoch: existing?.epoch ?? 0,
          touched: tick(),
        },
      }),
    }));
  },

  change: (root, path, text) => {
    const key = bufferKey(root, path);
    const existing = get().buffers[key];
    if (!existing) return;
    // The base has no `\r\n`, so a text that kept the file's would never equal it, and would stay a draft after it was saved.
    const editorText = toEditorText(text);
    const draft = editorText === existing.baseText ? null : editorText;
    if (draft === existing.draft) return;
    set((state) => ({ buffers: { ...state.buffers, [key]: { ...existing, draft, touched: tick() } } }));
  },

  discard: (root, path) => {
    const key = bufferKey(root, path);
    const existing = get().buffers[key];
    if (existing === undefined || (existing.draft ?? null) === null) return;
    set((state) => ({ buffers: { ...state.buffers, [key]: { ...existing, draft: null, epoch: existing.epoch + 1 } } }));
  },

  saved: (root, path, version) => {
    const key = bufferKey(root, path);
    const existing = get().buffers[key];
    const baseText = toEditorText(version.text);
    const typed = existing?.draft ?? null;
    set((state) => ({
      buffers: trimmed({
        ...state.buffers,
        [key]: {
          root,
          path,
          baseFingerprint: version.fingerprint,
          baseText,
          // Text typed while the save ran is still the person's to save or keep.
          draft: typed !== null && typed !== baseText ? typed : null,
          epoch: existing?.epoch ?? 0,
          touched: tick(),
        },
      }),
    }));
  },

  adopt: (root, path, version) => {
    const key = bufferKey(root, path);
    set((state) => ({
      buffers: trimmed({
        ...state.buffers,
        [key]: {
          root,
          path,
          baseFingerprint: version.fingerprint,
          baseText: toEditorText(version.text),
          draft: null,
          epoch: (state.buffers[key]?.epoch ?? 0) + 1,
          touched: tick(),
        },
      }),
    }));
  },

  setSaving: (root, path, saving) => {
    const key = bufferKey(root, path);
    if (Boolean(get().saving[key]) === saving) return;
    set((state) => {
      const next = { ...state.saving };
      if (saving) next[key] = true;
      else delete next[key];
      return { saving: next };
    });
  },
}));

/** The paths under `root` with unsaved work, in path order. */
export function dirtyPathsOf(buffers: Readonly<Record<string, BufferEntry>>, root: string): string[] {
  return Object.values(buffers)
    .filter((buffer) => buffer.root === root && buffer.draft !== null)
    .map((buffer) => buffer.path)
    .sort();
}

/** The paths under `root` with unsaved work now, for code that is not a component. */
export function dirtyPaths(root: string): string[] {
  return dirtyPathsOf(useBufferStore.getState().buffers, root);
}
