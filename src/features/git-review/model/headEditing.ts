/**
 * What makes the head's editor of a diff editable (design §12.13): the shared
 * editing extension, the text it starts from and the lens that keeps the
 * round's line numbers true to what the reader is typing.
 */

import { editingExtension } from '@/features/file-edit';

import { createEditLens, type EditLens } from './editLens';
import { fromEditorText, toEditorText } from './editText';

import type { Extension } from '@codemirror/state';

/** What a column gives its diff to edit through. */
export interface DiffEdit {
  /**
   * The text the head's editor starts from, asked each time the editors are built: the reader's latest text, else
   * their draft, else the file on disk.
   */
  text: () => string;
  /** Another number builds the editors again from `text()`: the draft was replaced from outside the editor. */
  revision: number;
  /** The editor's text changed. It is the file's text, not the editor's (`fromEditorText`). */
  onChange: (text: string) => void;
  /** ⌘S in the editor, with the text it holds. */
  onSave: (text: string) => void;
}

export interface HeadEditing {
  /** The document the editor starts with. */
  doc: string;
  lens: EditLens;
  extension: Extension;
  /** What the editor holds now, as the file's text. */
  text: () => string;
  /** Saves what the editor holds. */
  save: () => void;
}

/**
 * `original` is the round's head as the editor shows it, the text its lines
 * are numbered by; `merged` is whether a merge view shows both versions.
 */
export function headEditing(original: string, edit: DiffEdit, merged: boolean): HeadEditing {
  const { doc, bare } = toEditorText(edit.text(), merged);
  // The extension reports the whole document with each change, so the editor never has to be asked for it.
  let held = doc;
  const text = (): string => fromEditorText(held, bare);
  const lens = createEditLens(original, doc);
  return {
    doc,
    lens,
    text,
    save: () => edit.onSave(text()),
    extension: [
      editingExtension({
        onChange: (next) => {
          held = next;
          edit.onChange(text());
        },
        onSave: () => edit.onSave(text()),
      }),
      lens.extension,
    ],
  };
}
