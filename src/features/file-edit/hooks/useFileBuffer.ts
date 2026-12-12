import { useMemo } from 'react';

import { useShallow } from 'zustand/react/shallow';

import { bufferKey, dirtyPathsOf, useBufferStore } from '../stores/bufferStore';

import type { FileVersion } from '../model/types';

const NONE: readonly string[] = [];

/** What an editor needs of a file's unsaved work. */
export interface FileBuffer {
  /** The editor's text once it differs from the disk version it started from; `null` while it does not. */
  draft: string | null;
  dirty: boolean;
  /** The fingerprint of the disk version the editor started from; a save carries it. */
  baseFingerprint: string | null;
  /** What an editor shows: the draft, else the disk version's text; `null` before `start`. */
  text: string | null;
  /** Moves when the text under an editor is replaced from outside it (the disk's version was taken, or a merge was saved): the editor starts again from `text`. */
  epoch: number;
  /** Begins editing from a disk version (no-op if a draft exists for it). */
  start: (version: FileVersion) => void;
  /** The editor's text (callers debounce ~250 ms and flush on unmount). */
  change: (text: string) => void;
  discard: () => void;
}

/**
 * Unsaved work on one file, kept outside the editor so a column or a viewer can
 * unmount and come back to it.
 */
export function useFileBuffer(root: string, path: string): FileBuffer {
  const buffer = useBufferStore((state) => state.buffers[bufferKey(root, path)]);
  const actions = useMemo(() => {
    const { start, change, discard } = useBufferStore.getState();
    return {
      start: (version: FileVersion) => start(root, path, version),
      change: (text: string) => change(root, path, text),
      discard: () => discard(root, path),
    };
  }, [root, path]);
  const draft = buffer?.draft ?? null;
  return {
    draft,
    dirty: draft !== null,
    baseFingerprint: buffer?.baseFingerprint ?? null,
    text: buffer ? draft ?? buffer.baseText : null,
    epoch: buffer?.epoch ?? 0,
    ...actions,
  };
}

/** The files under `root` with unsaved work, in path order. */
export function useDirtyPaths(root: string | null): readonly string[] {
  return useBufferStore(useShallow((state) => (root ? dirtyPathsOf(state.buffers, root) : NONE)));
}
