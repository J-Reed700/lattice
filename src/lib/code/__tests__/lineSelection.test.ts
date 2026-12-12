import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';
import { fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { lineSelection, selectedLines, setLineSelection, type LineSelectionOptions } from '../lineSelection';
import { rangeHighlight, rangeHighlightField, setRangeHighlight } from '../rangeHighlight';

const DOC = ['one', 'two', 'three', 'four', 'five', 'six'].join('\n');

const views = new Set<EditorView>();

/**
 * An editor with the selection extension, and the three things a reader does
 * with the pointer. jsdom has no layout, so the line under the pointer is
 * given: `press` and `dragTo` say which line it is over.
 */
function openEditor(extensions: Extension[] = [], options: Partial<LineSelectionOptions> = {}) {
  const onSelect = vi.fn();
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: DOC, extensions: [lineSelection({ onSelect, className: 'picked', ...options }), ...extensions] }),
  });
  views.add(view);

  const pointer = { line: 1 };
  vi.spyOn(view, 'lineBlockAtHeight').mockImplementation(() => view.lineBlockAt(view.state.doc.line(pointer.line).from));
  // The first element of the gutter is its hidden spacer; any other will do.
  const numbers = () => {
    const elements = view.dom.querySelectorAll('.cm-lineNumbers .cm-gutterElement');
    return elements[elements.length - 1]!;
  };
  return {
    view,
    onSelect,
    /** Closes the editor, as when its view goes away mid-drag. */
    close() {
      views.delete(view);
      view.destroy();
    },
    /** Presses a line number; false when the browser's own handling was prevented. */
    press(line: number, init: MouseEventInit = {}) {
      pointer.line = line;
      return fireEvent.mouseDown(numbers(), { button: 0, ...init });
    },
    dragTo(line: number) {
      pointer.line = line;
      fireEvent.mouseMove(window);
    },
    release: () => fireEvent.mouseUp(window),
    /** The window loses focus, as when the reader switches to another app mid-drag. */
    blur: () => fireEvent.blur(window),
    select: (startLine: number, endLine: number) => view.dispatch({ effects: setLineSelection.of({ startLine, endLine }) }),
  };
}

/** The 1-based numbers of the lines carrying a class. */
const marked = (view: EditorView, className: string) =>
  [...view.dom.querySelectorAll('.cm-line')].flatMap((line, index) => (line.classList.contains(className) ? [index + 1] : []));

afterEach(() => {
  for (const view of views) view.destroy();
  views.clear();
});

describe('lineSelection: picking', () => {
  it('reports the line whose number is clicked', () => {
    const { press, onSelect, release } = openEditor();
    press(3);
    release();
    expect(onSelect).toHaveBeenCalledOnce();
    expect(onSelect).toHaveBeenCalledWith({ startLine: 3, endLine: 3 });
  });

  it('keeps a primary press from starting a text selection and leaves the other buttons alone', () => {
    const { press, onSelect, release } = openEditor();
    expect(press(2)).toBe(false);
    release();
    expect(onSelect).toHaveBeenCalledOnce();

    expect(press(4, { button: 2 })).toBe(true);
    expect(onSelect).toHaveBeenCalledOnce();
  });

  it('extends a shift-click from the first line of what is selected, in either direction', () => {
    const { press, onSelect, release, select } = openEditor();
    select(3, 3);
    press(5, { shiftKey: true });
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 3, endLine: 5 });

    press(1, { shiftKey: true });
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 1, endLine: 3 });
  });

  it('extends from the first line of a longer selection, not from where it ends', () => {
    const { press, onSelect, release, select } = openEditor();
    select(2, 4);
    press(6, { shiftKey: true });
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 2, endLine: 6 });
  });

  it('picks just the pressed line when shift-clicking with nothing selected', () => {
    const { press, onSelect, release } = openEditor();
    press(4, { shiftKey: true });
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 4, endLine: 4 });
  });

  it('clears the pick when its one line is clicked again', () => {
    const { press, onSelect, release, select } = openEditor();
    select(3, 3);
    press(3);
    release();
    expect(onSelect).toHaveBeenCalledOnce();
    expect(onSelect).toHaveBeenCalledWith(null);
  });

  it('starts a new pick, rather than clearing, when a line of a longer selection is clicked', () => {
    const { press, onSelect, release, select } = openEditor();
    select(2, 4);
    press(2);
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 2, endLine: 2 });

    press(3);
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 3, endLine: 3 });
  });

  it('does not clear on a shift-click of the one selected line', () => {
    const { press, onSelect, release, select } = openEditor();
    select(3, 3);
    press(3, { shiftKey: true });
    release();
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 3, endLine: 3 });
  });
});

describe('lineSelection: dragging', () => {
  it('picks the run from where the press began to the line under the pointer, either way', () => {
    const { press, dragTo, onSelect, release } = openEditor();
    press(3);
    dragTo(5);
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 3, endLine: 5 });
    dragTo(1);
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 1, endLine: 3 });
    release();
  });

  it('drags from the start of the selection when the press was a shift-click', () => {
    const { press, dragTo, onSelect, release, select } = openEditor();
    select(2, 3);
    press(4, { shiftKey: true });
    dragTo(6);
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 2, endLine: 6 });
    release();
  });

  it('stops following the pointer once the button is released', () => {
    const { press, dragTo, onSelect, release } = openEditor();
    press(2);
    release();
    onSelect.mockClear();
    dragTo(5);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('stops following the pointer when the editor is destroyed mid-drag', () => {
    const { close, press, dragTo, onSelect } = openEditor();
    press(2);
    close();
    onSelect.mockClear();
    dragTo(4);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('reports a move only when the pointer reaches another line', () => {
    const { press, dragTo, onSelect, release } = openEditor();
    press(3);
    dragTo(3);
    dragTo(3);
    expect(onSelect).toHaveBeenCalledOnce();

    dragTo(4);
    dragTo(4);
    expect(onSelect).toHaveBeenCalledTimes(2);
    expect(onSelect).toHaveBeenLastCalledWith({ startLine: 3, endLine: 4 });
    release();
  });

  it('stops following the pointer when the window loses focus mid-drag', () => {
    const { press, dragTo, onSelect, blur } = openEditor();
    press(2);
    blur();
    onSelect.mockClear();
    dragTo(5);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('ends a drag whose release went missing when the next press only clears the pick', () => {
    const { press, dragTo, onSelect, select } = openEditor();
    press(2);
    select(2, 2);
    press(2);
    expect(onSelect).toHaveBeenLastCalledWith(null);

    onSelect.mockClear();
    dragTo(5);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('follows only the latest press when a release went missing', () => {
    const { press, dragTo, onSelect, release } = openEditor();
    press(2);
    press(5);
    onSelect.mockClear();
    dragTo(6);
    expect(onSelect).toHaveBeenCalledOnce();
    expect(onSelect).toHaveBeenCalledWith({ startLine: 5, endLine: 6 });
    release();
  });
});

describe('lineSelection: set from outside', () => {
  it('shows exactly the selected lines, moves them, and clears them', () => {
    const { view, select } = openEditor();
    expect(marked(view, 'picked')).toEqual([]);
    expect(selectedLines(view.state)).toBeNull();

    select(2, 4);
    expect(marked(view, 'picked')).toEqual([2, 3, 4]);
    expect(selectedLines(view.state)).toEqual({ startLine: 2, endLine: 4 });

    select(6, 6);
    expect(marked(view, 'picked')).toEqual([6]);

    view.dispatch({ effects: setLineSelection.of(null) });
    expect(marked(view, 'picked')).toEqual([]);
    expect(selectedLines(view.state)).toBeNull();
  });

  it('does not report what it is given: only the reader speaks through onSelect', () => {
    const { select, onSelect } = openEditor();
    select(2, 4);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('does not show a pick until the owner sets it back', () => {
    const { view, press, release } = openEditor();
    press(3);
    release();
    expect(marked(view, 'picked')).toEqual([]);
    expect(selectedLines(view.state)).toBeNull();
  });

  it('marks only the lines the document has, whichever way the range overhangs', () => {
    const { view, select } = openEditor();
    select(5, 40);
    expect(marked(view, 'picked')).toEqual([5, 6]);
    select(-2, 2);
    expect(marked(view, 'picked')).toEqual([1, 2]);
    select(8, 9);
    expect(marked(view, 'picked')).toEqual([]);
  });

  it('marks the same line numbers again when the text changes underneath it', () => {
    const { view, select } = openEditor();
    select(2, 5);
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: 'a\nb\nc' } });
    expect(marked(view, 'picked')).toEqual([2, 3]);
  });

  it('reads as no selection in a state that has no line selection', () => {
    expect(selectedLines(EditorState.create({ doc: DOC }))).toBeNull();
  });
});

describe('lineSelection: with other extensions', () => {
  it('gives the line to an excluded range that covers it, and takes it back when that clears', () => {
    const { view, select } = openEditor([rangeHighlight({ className: 'referenced' })], { exclude: rangeHighlightField });
    select(2, 4);
    view.dispatch({ effects: setRangeHighlight.of({ startLine: 4, endLine: 5 }) });
    expect(marked(view, 'picked')).toEqual([2, 3]);
    expect(marked(view, 'referenced')).toEqual([4, 5]);

    view.dispatch({ effects: setRangeHighlight.of(null) });
    expect(marked(view, 'picked')).toEqual([2, 3, 4]);
    expect(marked(view, 'referenced')).toEqual([]);
  });

  it('marks a line a range highlight covers too, when no range is excluded', () => {
    const { view, select } = openEditor([rangeHighlight({ className: 'referenced' })]);
    select(2, 4);
    view.dispatch({ effects: setRangeHighlight.of({ startLine: 4, endLine: 5 }) });
    expect(marked(view, 'picked')).toEqual([2, 3, 4]);
    expect(marked(view, 'referenced')).toEqual([4, 5]);
  });

  it('still hears the gutter when the editor sets up its own line numbers', () => {
    const { view, press, onSelect, release } = openEditor([lineNumbers({ formatNumber: (line) => `L${line}` })]);
    expect(view.dom.querySelector('.cm-lineNumbers')).toHaveTextContent('L1');

    press(4);
    release();
    expect(onSelect).toHaveBeenCalledWith({ startLine: 4, endLine: 4 });
  });

  it("keeps each editor's selection to itself", () => {
    const first = openEditor();
    const second = openEditor();
    first.select(1, 2);
    expect(marked(first.view, 'picked')).toEqual([1, 2]);
    expect(marked(second.view, 'picked')).toEqual([]);

    second.press(5);
    second.release();
    expect(second.onSelect).toHaveBeenCalledWith({ startLine: 5, endLine: 5 });
    expect(first.onSelect).not.toHaveBeenCalled();
  });
});
