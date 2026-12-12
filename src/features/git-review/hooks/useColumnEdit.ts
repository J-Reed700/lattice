import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from 'react';

import { isEditable, useFileBuffer, useFileForEdit, useSaveFile } from '@/features/file-edit';

import { sameText } from '../model/editText';
import { registerColumnFlush, useEditViewStore } from '../stores/editViewStore';

import type { DiffEdit } from '../model/headEditing';

/** How long typing pauses before it is written to the buffer, which the shared feature asks callers to wait. */
const BUFFER_DELAY_MS = 250;

export interface ColumnEditInput {
  /** The repository's folder; without one there is nothing to save to. */
  root: string | null;
  path: string;
  /** The page is in Edit mode. */
  editing: boolean;
  /** The round's two versions of the file have been read, so `blocked` and `headText` can be trusted. */
  loaded: boolean;
  /** Why the round's file can't be edited (`columnEditBlock`), or `null`. */
  blocked: string | null;
  /** The round's head text, which the file on disk is compared with. */
  headText: string | null;
}

export interface ColumnEdit {
  /** What the diff view is typed in through; `null` while the file can't be, the buffer is not on the file read yet, or the page isn't in Edit mode. */
  edit: DiffEdit | null;
  /** Why this column is read-only, while the page is in Edit mode. */
  reason: string | null;
  /** The editor holds text that is not on disk. */
  dirty: boolean;
  /** The file on disk is not the round's version, which the column draws the changes against. */
  moved: boolean;
  saving: boolean;
  /** Saves what the editor holds. */
  save: () => void;
}

/** What the editor reported that the buffer has not heard yet, and the buffer's epoch it was typed under. */
interface Typed {
  text: string;
  epoch: number;
}

/**
 * One column's side of Edit mode (design §12.13): the file read for editing,
 * the unsaved text kept outside the editor so the column can scroll out of the
 * strip and back, and the save. The editor reports each change; this writes it
 * to the buffer once typing pauses, when the page asks for it (`flushColumnEdits`),
 * when Edit ends and when the column unmounts. What was written is the buffer's
 * from then on, and nothing is held over from one Edit to the next.
 *
 * What the editor starts from is its own latest text that the buffer has not
 * heard yet, else the buffer's: the draft, else the file as read, and it is not
 * typed in until the buffer is on the file just read. When the buffer's text is
 * replaced from outside the editor (the reader took the disk's version in the
 * conflict dialog, or saved a merge of the two) its epoch moves, and the editor
 * is built again.
 */
export function useColumnEdit({ root, path, editing, loaded, blocked, headText }: ColumnEditInput): ColumnEdit {
  const wanted = editing && loaded && blocked === null && root !== null;
  const file = useFileForEdit(root, path, wanted);
  const buffer = useFileBuffer(root ?? '', path);
  const { save: saveFile, saving } = useSaveFile();
  const version = wanted && isEditable(file.version) ? file.version : null;
  const refused = wanted && file.version !== undefined && !isEditable(file.version) ? file.version.reason : null;
  const savedHere = useEditViewStore((state) => state.saved.includes(path));
  // A file the reader saved here is no longer the round's, and that is no surprise.
  const moved = version !== null && headText !== null && !savedHere && !sameText(version.text, headText);

  const typed = useRef<Typed | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const current = useRef({ root, path, buffer, file, saveFile });
  useLayoutEffect(() => {
    current.current = { root, path, buffer, file, saveFile };
  });

  /** Hands what was typed to the buffer, which is the text's keeper from then on. */
  const flush = useCallback(() => {
    clearTimeout(timer.current);
    timer.current = undefined;
    const pending = typed.current;
    typed.current = null;
    const latest = current.current.buffer;
    // Text typed under an earlier epoch was replaced from outside the editor since; it is not the reader's any more.
    if (pending !== null && pending.epoch === latest.epoch) latest.change(pending.text);
  }, []);
  // The page asks for it before it counts what is unsaved, and the column gives it when it leaves the strip.
  useEffect(() => {
    const unregister = registerColumnFlush(flush);
    return () => {
      unregister();
      flush();
    };
  }, [flush]);
  // What is still waiting when Edit ends goes to the buffer, so it is asked about and not lost, and a later Edit starts from the buffer.
  useEffect(() => {
    if (!editing) flush();
  }, [editing, flush]);

  // The buffer starts from the file as read, each time it is read. A draft stays against the version it was made from,
  // which is why text still waiting goes in first: it is the reader's, and a disk that moved is for the save to find.
  useEffect(() => {
    if (version === null) return;
    flush();
    current.current.buffer.start(version);
  }, [flush, version]);
  // The editor is typed in once the buffer is on this read: before that it holds what an earlier session left.
  const started = version !== null && (buffer.dirty || buffer.baseFingerprint === version.fingerprint);

  // Which of the page's files the disk has moved on from, for the page to read the round again once.
  useEffect(() => {
    useEditViewStore.getState().noteMoved(path, moved);
    return () => useEditViewStore.getState().noteMoved(path, false);
  }, [moved, path]);

  const { epoch } = buffer;
  // Asked each time the editor is built; the render's own values, so a build in this commit starts from the buffer as it is now.
  const text = useCallback((): string => {
    const own = typed.current !== null && typed.current.epoch === epoch ? typed.current.text : null;
    return own ?? buffer.text ?? '';
  }, [buffer.text, epoch]);

  const onChange = useCallback(
    (next: string) => {
      typed.current = { text: next, epoch: current.current.buffer.epoch };
      clearTimeout(timer.current);
      timer.current = setTimeout(flush, BUFFER_DELAY_MS);
    },
    [flush],
  );

  const save = useCallback(
    async (next: string) => {
      const { root: folder, path: name, saveFile: write, file: read } = current.current;
      if (folder === null) return;
      typed.current = { text: next, epoch: current.current.buffer.epoch };
      flush();
      const result = await write(folder, name, next);
      if (result.kind === 'saved') {
        useEditViewStore.getState().noteSaved(name);
        read.refetch();
      }
    },
    [flush],
  );

  const edit = useMemo<DiffEdit | null>(
    () => (started ? { text, revision: epoch, onChange, onSave: (next) => void save(next) } : null),
    [epoch, onChange, save, started, text],
  );

  return {
    edit,
    reason: editing ? (blocked ?? refused) : null,
    dirty: buffer.dirty,
    moved: editing && moved,
    saving: root !== null && saving(root, path),
    save: () => void save(text()),
  };
}
