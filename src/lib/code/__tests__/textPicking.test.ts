import { EditorState } from '@codemirror/state';
import { Decoration, EditorView, WidgetType } from '@codemirror/view';
import { fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { activeTextSelection, lineRangeForPositions, selectionLineRange, textPicking } from '../textPicking';

const DOC = ['alpha', 'beta', 'gamma', 'delta', 'epsilon'].join('\n');

const views = new Set<EditorView>();

function openEditor() {
  const pick = vi.fn();
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: DOC, extensions: [textPicking(pick)] }),
  });
  views.add(view);
  return { view, pick };
}

afterEach(() => {
  window.getSelection()?.removeAllRanges();
  for (const view of views) view.destroy();
  views.clear();
});

describe('selectionLineRange and lineRangeForPositions', () => {
  it('returns null for an empty selection and inclusive 1-based lines for a non-empty one', () => {
    const state = EditorState.create({ doc: DOC });
    expect(selectionLineRange(state)).toBeNull();
    expect(lineRangeForPositions(state.doc, 4, 4)).toBeNull();

    const single = EditorState.create({
      doc: DOC,
      selection: { anchor: state.doc.line(2).from + 1, head: state.doc.line(2).to },
    });
    expect(selectionLineRange(single)).toEqual({ startLine: 2, endLine: 2 });

    const multi = EditorState.create({
      doc: DOC,
      selection: { anchor: state.doc.line(2).from + 2, head: state.doc.line(4).from + 3 },
    });
    expect(selectionLineRange(multi)).toEqual({ startLine: 2, endLine: 4 });
  });

  it('does not include a trailing line when the selection ends at its column 0', () => {
    const state = EditorState.create({ doc: DOC });
    const withTrailing = EditorState.create({
      doc: DOC,
      selection: { anchor: state.doc.line(2).from, head: state.doc.line(5).from },
    });
    expect(selectionLineRange(withTrailing)).toEqual({ startLine: 2, endLine: 4 });
  });

  it('normalizes backwards selections', () => {
    const state = EditorState.create({ doc: DOC });
    expect(lineRangeForPositions(state.doc, state.doc.line(4).to, state.doc.line(2).from)).toEqual({
      startLine: 2,
      endLine: 4,
    });
  });
});

describe('textPicking', () => {
  it('picks the selected lines on mouseup anywhere on the window after a pointer selection', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(2).from + 1, head: view.state.doc.line(4).from + 2 },
      userEvent: 'select.pointer',
    });
    expect(pick).not.toHaveBeenCalled();

    fireEvent.mouseUp(window);
    expect(pick).toHaveBeenCalledExactlyOnceWith({ startLine: 2, endLine: 4 });
  });

  it('excludes a trailing line when a pointer drag ends at column 0', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(2).from, head: view.state.doc.line(4).from },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(document.body);
    expect(pick).toHaveBeenCalledExactlyOnceWith({ startLine: 2, endLine: 3 });
  });

  it('picks nothing for a pointer click that leaves an empty selection', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(3).from + 1 },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(window);
    expect(pick).not.toHaveBeenCalled();
  });

  it('picks nothing for a programmatic selection that did not come from the pointer', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(2).from, head: view.state.doc.line(4).to },
    });
    fireEvent.mouseUp(window);
    expect(pick).not.toHaveBeenCalled();
  });

  it('cancels an in-progress pointer selection when the window blurs', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(1).from, head: view.state.doc.line(3).to },
      userEvent: 'select.pointer',
    });
    fireEvent.blur(window);
    fireEvent.mouseUp(window);
    expect(pick).not.toHaveBeenCalled();
  });

  it('cleans up window listeners when the editor is destroyed', () => {
    const { view, pick } = openEditor();
    view.dispatch({
      selection: { anchor: view.state.doc.line(1).from, head: view.state.doc.line(2).to },
      userEvent: 'select.pointer',
    });
    view.destroy();
    views.delete(view);
    fireEvent.mouseUp(window);
    expect(pick).not.toHaveBeenCalled();
  });

  it('picks via DOM selection fallback on double-click and ignores selections inside inline blocks', () => {
    class InlineCard extends WidgetType {
      toDOM() {
        const element = document.createElement('div');
        element.className = 'cm-inline-block';
        element.textContent = 'tangent prose';
        return element;
      }
    }

    const pick = vi.fn();
    const view = new EditorView({
      parent: document.body,
      state: EditorState.create({
        doc: DOC,
        extensions: [
          EditorView.editable.of(false),
          textPicking(pick),
          EditorView.decorations.of(
            Decoration.set([Decoration.widget({ widget: new InlineCard(), block: true, side: 1 }).range(DOC.indexOf('\n'))]),
          ),
        ],
      }),
    });
    views.add(view);

    // Double-click inside a read-only code line: browser creates the DOM selection between mousedown and mouseup.
    const line2 = view.dom.querySelectorAll('.cm-line')[1]!;
    const textNode = line2.firstChild!;
    fireEvent.mouseDown(line2, { button: 0, detail: 2, clientX: 10, clientY: 10 });
    const domRange = document.createRange();
    domRange.setStart(textNode, 0);
    domRange.setEnd(textNode, 4);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(domRange);

    expect(activeTextSelection(view)).toEqual({ range: { startLine: 2, endLine: 2 }, text: 'beta' });

    fireEvent.mouseUp(window, { button: 0, detail: 2, clientX: 10, clientY: 10 });
    expect(pick).toHaveBeenCalledExactlyOnceWith({ startLine: 2, endLine: 2 });

    // Selecting text inside an inline tangent card must not report as a code selection.
    pick.mockClear();
    const card = view.dom.querySelector('.cm-inline-block')!;
    const cardRange = document.createRange();
    cardRange.setStart(card.firstChild!, 0);
    cardRange.setEnd(card.firstChild!, 7);
    selection.removeAllRanges();
    selection.addRange(cardRange);

    expect(activeTextSelection(view)).toBeNull();
    fireEvent.mouseDown(card, { button: 0, detail: 2, clientX: 10, clientY: 10 });
    fireEvent.mouseUp(window, { button: 0, detail: 2, clientX: 10, clientY: 10 });
    expect(pick).not.toHaveBeenCalled();
  });

  it('ignores pointer selections in editable views when readOnlyOnly is set and calls onClear on empty click', () => {
    const pick = vi.fn();
    const onClear = vi.fn();
    const editableView = new EditorView({
      parent: document.body,
      state: EditorState.create({
        doc: DOC,
        extensions: [EditorView.editable.of(true), textPicking(pick, { readOnlyOnly: true, onClear })],
      }),
    });
    views.add(editableView);

    editableView.dispatch({
      selection: { anchor: editableView.state.doc.line(1).from, head: editableView.state.doc.line(2).to },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(window);
    expect(pick).not.toHaveBeenCalled();
    expect(onClear).not.toHaveBeenCalled();

    const readOnlyView = new EditorView({
      parent: document.body,
      state: EditorState.create({
        doc: DOC,
        extensions: [EditorView.editable.of(false), textPicking(pick, { readOnlyOnly: true, onClear })],
      }),
    });
    views.add(readOnlyView);

    const line1 = readOnlyView.dom.querySelectorAll('.cm-line')[0]!;
    fireEvent.mouseDown(line1, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    fireEvent.mouseUp(window, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    expect(pick).not.toHaveBeenCalled();
    expect(onClear).toHaveBeenCalledOnce();
  });
});
