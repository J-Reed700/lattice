import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { searchPanelOpen } from '@codemirror/search';
import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, keymap } from '@codemirror/view';

export interface EditingOptions {
  /** ⌘S (Ctrl+S) was pressed in the editor. */
  onSave: () => void;
  /** The document changed; `text` is all of it, with `\n` line breaks. */
  onChange: (text: string) => void;
}

/**
 * What the default keymap binds that Explorer and Review use for themselves:
 * ⌘[ and ⌘] step back and forward through the files opened, not indent a line.
 */
const TAKEN_BY_THE_PAGE = new Set(['Mod-[', 'Mod-]']);

/** The editor's own keys, less what the page keeps. */
const editingKeys = defaultKeymap.filter((binding) => !(binding.key && TAKEN_BY_THE_PAGE.has(binding.key)));

/** How a file's editor is when it cannot be edited: what a viewer is. */
export const readOnlyExtension: Extension = [EditorState.readOnly.of(true), EditorView.editable.of(false)];

/**
 * A code view that can be edited. It makes the document editable, with undo and
 * redo and the editing keys; ⌘S calls `onSave`, and every change is reported with
 * the whole text. Put it in a `Compartment` and swap it with `readOnlyExtension`,
 * so entering or leaving Edit keeps the view, its scroll and its folds.
 */
export function editingExtension({ onSave, onChange }: EditingOptions): Extension {
  return [
    EditorState.readOnly.of(false),
    EditorView.editable.of(true),
    history(),
    keymap.of([
      {
        key: 'Mod-s',
        preventDefault: true,
        run: () => {
          onSave();
          return true;
        },
      },
      ...historyKeymap,
      ...editingKeys,
      // Tab indents, as in any code editor, so Esc is the way out of the editor for
      // someone who navigates by keyboard (unless it is closing the find bar).
      indentWithTab,
      {
        key: 'Escape',
        run: (view) => {
          if (searchPanelOpen(view.state)) return false;
          view.contentDOM.blur();
          return true;
        },
      },
    ]),
    EditorView.updateListener.of((update) => {
      if (update.docChanged) onChange(update.state.doc.toString());
    }),
    EditorView.editorAttributes.of({ class: 'cm-editing' }),
  ];
}
