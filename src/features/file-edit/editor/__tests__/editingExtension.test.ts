import { openSearchPanel, search } from '@codemirror/search';
import { Compartment, EditorState, type Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { editingExtension, readOnlyExtension } from '../editingExtension';

const views: EditorView[] = [];

function mount(doc: string, extensions: Extension[], options = { onSave: vi.fn(), onChange: vi.fn() }) {
  const host = document.createElement('div');
  document.body.append(host);
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc,
      extensions: [...extensions, editingExtension(options), EditorView.contentAttributes.of({ tabindex: '0' })],
    }),
  });
  views.push(view);
  return { view, ...options };
}

/** A key press as the editor receives it: Ctrl, which is what Mod is where there is no Command key. */
function press(view: EditorView, key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
  view.contentDOM.dispatchEvent(event);
  return event;
}

afterEach(() => {
  for (const view of views.splice(0)) {
    view.dom.parentElement?.remove();
    view.destroy();
  }
});

describe('editingExtension', () => {
  it('makes the document editable', () => {
    const { view } = mount('hello', []);

    expect(view.state.facet(EditorView.editable)).toBe(true);
    expect(view.state.readOnly).toBe(false);
    expect(view.dom).toHaveClass('cm-editing');
  });

  it('reports every change with the whole text, and nothing for a move of the cursor', () => {
    const { view, onChange } = mount('hello', []);

    view.dispatch({ changes: { from: 5, insert: ' world' } });
    expect(onChange).toHaveBeenLastCalledWith('hello world');

    view.dispatch({ selection: { anchor: 2 } });
    expect(onChange).toHaveBeenCalledTimes(1);

    view.dispatch({ changes: { from: 0, to: 5, insert: 'bye' } });
    expect(onChange).toHaveBeenLastCalledWith('bye world');
  });

  it('breaks lines with a plain newline whatever the file used', () => {
    const { view, onChange } = mount('a\r\nb', []);

    view.dispatch({ changes: { from: 0, insert: 'z' } });

    expect(onChange).toHaveBeenLastCalledWith('za\nb');
  });

  it('saves on the Mod-S key and keeps the page from handling it', () => {
    const { view, onSave } = mount('hello', []);

    const event = press(view, 's', { ctrlKey: true });

    expect(onSave).toHaveBeenCalledTimes(1);
    expect(event.defaultPrevented).toBe(true);
  });

  it('undoes and redoes', () => {
    const { view } = mount('hello', []);
    view.dispatch({ changes: { from: 5, insert: '!' } });
    expect(view.state.doc.toString()).toBe('hello!');

    press(view, 'z', { ctrlKey: true });
    expect(view.state.doc.toString()).toBe('hello');

    // Redo is Mod-Shift-Z on a Mac and Mod-Y elsewhere; a test without a platform has the latter.
    press(view, 'y', { ctrlKey: true });
    expect(view.state.doc.toString()).toBe('hello!');
  });

  it('indents with Tab', () => {
    const { view } = mount('x', []);
    view.dispatch({ selection: { anchor: 0 } });

    press(view, 'Tab');

    expect(view.state.doc.toString()).toMatch(/^\s+x$/);
  });

  it('leaves Mod-[ and Mod-] to the page, which steps back and forward through files with them', () => {
    const { view } = mount('x', []);

    const back = press(view, '[', { ctrlKey: true });
    const forward = press(view, ']', { ctrlKey: true });

    expect(view.state.doc.toString()).toBe('x');
    expect(back.defaultPrevented).toBe(false);
    expect(forward.defaultPrevented).toBe(false);
  });

  it('lets go of the keyboard on Escape, so Tab can leave the editor', () => {
    const { view } = mount('x', []);
    const blur = vi.spyOn(view.contentDOM, 'blur');

    press(view, 'Escape');

    expect(blur).toHaveBeenCalled();
  });

  it('keeps Escape for the find bar while it is open', () => {
    const { view } = mount('x', [search()]);
    openSearchPanel(view);
    const blur = vi.spyOn(view.contentDOM, 'blur');

    press(view, 'Escape');

    expect(blur).not.toHaveBeenCalled();
  });
});

describe('readOnlyExtension', () => {
  it('is what a viewer is, and swaps with editing in place', () => {
    const slot = new Compartment();
    const options = { onSave: vi.fn(), onChange: vi.fn() };
    const host = document.createElement('div');
    document.body.append(host);
    const view = new EditorView({
      parent: host,
      state: EditorState.create({ doc: 'hello', extensions: [slot.of(readOnlyExtension)] }),
    });
    views.push(view);
    expect(view.state.readOnly).toBe(true);
    expect(view.state.facet(EditorView.editable)).toBe(false);

    view.dispatch({ effects: slot.reconfigure(editingExtension(options)) });
    expect(view.state.readOnly).toBe(false);
    expect(view.state.facet(EditorView.editable)).toBe(true);
    view.dispatch({ changes: { from: 0, insert: 'x' } });
    expect(options.onChange).toHaveBeenCalledWith('xhello');

    view.dispatch({ effects: slot.reconfigure(readOnlyExtension) });
    expect(view.state.readOnly).toBe(true);
    expect(view.state.doc.toString()).toBe('xhello');
  });
});
