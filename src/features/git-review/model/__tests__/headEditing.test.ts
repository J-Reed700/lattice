import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { headEditing, type DiffEdit } from '../headEditing';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const views: EditorView[] = [];
afterEach(() => {
  for (const view of views.splice(0)) view.destroy();
});

function edit(text: string): DiffEdit {
  return { text: () => text, revision: 0, onChange: vi.fn(), onSave: vi.fn() };
}

/** The editor the shared extension and the lens are put in, over `original`, starting as `editing.doc` says. */
function typeIn(original: string, given: DiffEdit, merged: boolean) {
  const editing = headEditing(original, given, merged);
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: editing.doc, extensions: [EditorState.lineSeparator.of('\n'), editing.extension] }),
  });
  views.push(view);
  return { editing, view };
}

describe('what the editor starts from', () => {
  it('is the text the owner gives, as the editor holds text: line feeds, and a last line that ends where a merge view shows both versions', () => {
    expect(headEditing('a\nb\n', edit('a\r\nb'), true).doc).toBe('a\nb\n');
    expect(headEditing('a\nb', edit('a\nb'), false).doc).toBe('a\nb');
  });

  it('has a lens over the round’s text, so the lines a draft moved are known from the start', () => {
    const { editing, view } = typeIn('a\nb\n', edit('a\nnew\nb\n'), true);
    expect(editing.lens.edited(view.state)).toBe(true);
    expect(editing.lens.toEditor(view.state, 2)).toBe(3);
  });
});

describe('typing in it', () => {
  it('reports the file’s text with each change', () => {
    const given = edit('one\ntwo\n');
    const { view } = typeIn('one\ntwo\n', given, true);
    view.dispatch({ changes: { from: 3, insert: '!' } });
    expect(given.onChange).toHaveBeenLastCalledWith('one!\ntwo\n');
  });

  it('takes off the line break it drew on a file that has none, and keeps one the reader typed', () => {
    const given = edit('one\ntwo');
    const { editing, view } = typeIn('one\ntwo\n', given, true);
    expect(editing.text()).toBe('one\ntwo');
    view.dispatch({ changes: { from: 7, insert: 'x' } });
    expect(given.onChange).toHaveBeenLastCalledWith('one\ntwox');
    view.dispatch({ changes: { from: view.state.doc.length, insert: '\n' } });
    expect(given.onChange).toHaveBeenLastCalledWith('one\ntwox\n');
  });

  it('saves what it holds', () => {
    const given = edit('one\n');
    const { editing, view } = typeIn('one\n', given, true);
    view.dispatch({ changes: { from: 0, insert: 'zero\n' } });
    editing.save();
    expect(given.onSave).toHaveBeenCalledWith('zero\none\n');
    expect(editing.text()).toBe('zero\none\n');
  });
});
