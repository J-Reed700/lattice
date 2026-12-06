import { useCallback, useMemo, useState } from 'react';

import type { WorkspaceNoteDto } from '@/lib/bindings';

/** The words a learner writes in a lesson note. */
export type NoteText = { title: string; content: string };

/** A saved revision of a lesson note: what it said, and its revision. */
type NoteRevision = NoteText & { revision: number };

/**
 * A learner's edit to a lesson note: their text, and the saved revision it
 * began from. What they changed is the difference between the two; saving
 * writes against that revision, so a note that moved on since is never written over.
 */
export type NotebookEdit = { text: NoteText; base: NoteRevision };

/**
 * Where a lesson note stands, and the text its editor shows:
 * - `saved`: nothing of the learner's is unsaved. The editor shows the saved
 *   note, or the learner's own spelling of it while the note has not moved on.
 * - `unsaved`: the learner changed the revision that is still saved.
 * - `conflict`: the learner changed a revision the note has since moved on from.
 */
export type NoteEditState =
  | { kind: 'saved'; text: NoteText }
  | { kind: 'unsaved' | 'conflict'; text: NoteText; edit: NotebookEdit };

const revisionOf = (note: WorkspaceNoteDto): NoteRevision => ({ revision: note.revision, title: note.title, content: note.content });

/** A saved title is trimmed, so spaces around a title change nothing. */
const changesBase = ({ text, base }: NotebookEdit) => text.title.trim() !== base.title || text.content !== base.content;

export function noteEditState(note: WorkspaceNoteDto, edit: NotebookEdit | undefined): NoteEditState {
  const current = edit?.base.revision === note.revision;
  if (!edit || !changesBase(edit)) return { kind: 'saved', text: edit && current ? edit.text : revisionOf(note) };
  return { kind: current ? 'unsaved' : 'conflict', text: edit.text, edit };
}

/** The note an edit saves: the saved note's other fields, the learner's words, at the revision the edit began from. */
export function editedNote(note: WorkspaceNoteDto, edit: NotebookEdit): WorkspaceNoteDto {
  return { ...note, title: edit.text.title.trim(), content: edit.text.content, revision: edit.base.revision };
}

/** The edits of a course's lesson notes, by `programId:lessonId`. */
export interface NotebookDrafts {
  edits: Readonly<Record<string, NotebookEdit>>;
  /** Records the learner's text. An edit with no change of its own begins again from the note shown. */
  write: (key: string, note: WorkspaceNoteDto, text: NoteText) => void;
  /** Discards the edit, so the note shows what is saved. */
  drop: (key: string) => void;
  /** Moves the edit onto the note the learner now sees, so saving it replaces that revision. */
  rebase: (key: string, note: WorkspaceNoteDto) => void;
  /** After a save: discards the edit when the save wrote all of it, else moves it onto the saved revision. */
  settle: (key: string, saved: WorkspaceNoteDto) => void;
  /** Discards every edit. */
  clear: () => void;
}

function without(edits: Readonly<Record<string, NotebookEdit>>, key: string) {
  const rest = { ...edits };
  delete rest[key];
  return rest;
}

export function useNotebookDrafts(): NotebookDrafts {
  const [edits, setEdits] = useState<Readonly<Record<string, NotebookEdit>>>({});
  const write = useCallback((key: string, note: WorkspaceNoteDto, text: NoteText) => {
    setEdits((current) => {
      const edit = current[key];
      return { ...current, [key]: { text, base: edit && changesBase(edit) ? edit.base : revisionOf(note) } };
    });
  }, []);
  const drop = useCallback((key: string) => setEdits((current) => without(current, key)), []);
  const rebase = useCallback((key: string, note: WorkspaceNoteDto) => {
    setEdits((current) => {
      const edit = current[key];
      return edit ? { ...current, [key]: { ...edit, base: revisionOf(note) } } : current;
    });
  }, []);
  const settle = useCallback((key: string, saved: WorkspaceNoteDto) => {
    setEdits((current) => {
      const edit = current[key];
      if (!edit) return current;
      if (edit.text.title === saved.title && edit.text.content === saved.content) return without(current, key);
      return { ...current, [key]: { ...edit, base: revisionOf(saved) } };
    });
  }, []);
  const clear = useCallback(() => setEdits({}), []);
  return useMemo(() => ({ edits, write, drop, rebase, settle, clear }), [edits, write, drop, rebase, settle, clear]);
}
