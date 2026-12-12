import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { EditorView } from '@codemirror/view';

import { editingExtension, isEditable, useFileBuffer, useFileForEdit, useSaveFile } from '@/features/file-edit';

import { registerEditFlush } from '../stores/explorerStore';

import type { Extension } from '@codemirror/state';

/** How long the editor waits after a keystroke before telling the buffer. */
const REPORT_AFTER_MS = 250;

export interface ExplorerEdit {
  /**
   * `loading` is Edit mode asked for and the file being read afresh; `ready` is an editor that can be typed
   * in; `unavailable` is a file the fresh read found cannot be edited after all (`reason` says why).
   */
  phase: 'off' | 'loading' | 'ready' | 'unavailable';
  reason: string | null;
  /** The extension that makes the viewer an editor, while `ready`. */
  extension: Extension | null;
  /** The text the editor starts from. It stays as it is while the person types, and moves only when the text is replaced under the editor (a merge saved, the disk's version taken). */
  startText: string | null;
  /** What the editor held as of its last report: for what is anchored to its lines. */
  liveText: string | null;
}

const OFF: ExplorerEdit = { phase: 'off', reason: null, extension: null, startText: null, liveText: null };

/**
 * Edit mode for the open file. When `enabled` it reads the file afresh, starts
 * the file's buffer from that version, and gives the viewer an editor
 * extension: what is typed goes to the buffer a beat later, ⌘S saves it against
 * the version the editor started from, and leaving the file (or Edit mode)
 * hands over what is still waiting. The unsaved text lives in the buffer, outside
 * the editor, so it is there when the file is opened again.
 */
export function useExplorerEdit(root: string, path: string, enabled: boolean): ExplorerEdit {
  const { version } = useFileForEdit(root, path, enabled);
  const buffer = useFileBuffer(root, path);
  const { save } = useSaveFile();
  const editable = isEditable(version) ? version : null;

  // What the editor starts from, taken once the buffer is on the read just made (or holds a
  // draft, which is kept against the version it was made from) and again whenever the text is
  // replaced under the editor. The save of one's own typing changes neither.
  const [session, setSession] = useState<{ text: string; epoch: number } | null>(null);
  const startable = editable !== null && buffer.text !== null && (buffer.dirty || buffer.baseFingerprint === editable.fingerprint);
  if (enabled && buffer.text !== null && (session === null ? startable : session.epoch !== buffer.epoch)) {
    setSession({ text: buffer.text, epoch: buffer.epoch });
  } else if (!enabled && session !== null) {
    setSession(null);
  }

  const { start, change } = buffer;
  const starting = session === null;
  useEffect(() => {
    if (editable && starting) start(editable);
  }, [editable, start, starting]);

  // What was typed and is not in the buffer yet.
  const waiting = useRef<{ text: string | null; timer: ReturnType<typeof setTimeout> | null }>({ text: null, timer: null });
  const flush = useCallback(() => {
    const pending = waiting.current;
    if (pending.timer !== null) clearTimeout(pending.timer);
    pending.timer = null;
    if (pending.text === null) return;
    const text = pending.text;
    pending.text = null;
    change(text);
  }, [change]);
  const report = useCallback(
    (text: string) => {
      const pending = waiting.current;
      pending.text = text;
      pending.timer ??= setTimeout(flush, REPORT_AFTER_MS);
    },
    [flush],
  );

  const latest = useRef({ text: buffer.text, dirty: buffer.dirty });
  useEffect(() => {
    latest.current = { text: buffer.text, dirty: buffer.dirty };
  });
  const saveNow = useCallback(() => {
    const typed = waiting.current.text;
    const text = typed ?? latest.current.text;
    // Nothing typed and nothing unsaved: there is nothing to write.
    if (text === null || (typed === null && !latest.current.dirty)) return;
    flush();
    void save(root, path, text);
  }, [flush, path, root, save]);

  // The editor is built once. Its callbacks read the latest through refs, so it is not rebuilt as they change.
  const reportRef = useRef(report);
  const saveNowRef = useRef(saveNow);
  const flushRef = useRef(flush);
  useEffect(() => {
    reportRef.current = report;
    saveNowRef.current = saveNow;
    flushRef.current = flush;
  });
  const extension = useMemo<Extension>(
    () => [
      editingExtension({ onSave: () => saveNowRef.current(), onChange: (text) => reportRef.current(text) }),
      // Clicking away from the editor is the moment a change of file or folder is most likely.
      EditorView.domEventHandlers({
        blur: () => {
          flushRef.current();
          return false;
        },
      }),
    ],
    [],
  );

  // Whoever is about to leave the file can ask for the text still waiting, and so does closing the editor.
  useEffect(() => {
    if (!enabled) return undefined;
    const unregister = registerEditFlush(flush);
    return () => {
      unregister();
      flush();
    };
  }, [enabled, flush]);

  if (!enabled) return OFF;
  if (version && !isEditable(version)) return { ...OFF, phase: 'unavailable', reason: version.reason };
  if (session === null) return { ...OFF, phase: 'loading' };
  return { phase: 'ready', reason: null, extension, startText: session.text, liveText: buffer.text };
}
