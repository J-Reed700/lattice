import { codeFolding, foldedRanges, foldEffect } from '@codemirror/language';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { highlightedLines, rangeHighlight, revealLines, setRangeHighlight } from '../rangeHighlight';

const DOC = ['one', 'two', 'three', 'four', 'five', 'six'].join('\n');

const views: EditorView[] = [];
function openEditor(doc = DOC) {
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc, extensions: [rangeHighlight({ className: 'referenced' }), codeFolding()] }),
  });
  views.push(view);
  return view;
}

/** The 1-based numbers of the lines carrying the highlight class. */
const highlighted = (view: EditorView) =>
  [...view.dom.querySelectorAll('.cm-line')].flatMap((line, index) => (line.classList.contains('referenced') ? [index + 1] : []));

const highlight = (view: EditorView, startLine: number, endLine: number) =>
  view.dispatch({ effects: setRangeHighlight.of({ startLine, endLine }) });

afterEach(() => {
  vi.restoreAllMocks();
  for (const view of views.splice(0)) view.destroy();
});

describe('rangeHighlight', () => {
  it('marks nothing until a range is set, then exactly the lines of that range', () => {
    const view = openEditor();
    expect(highlighted(view)).toEqual([]);
    expect(highlightedLines(view.state)).toBeNull();

    highlight(view, 2, 4);
    expect(highlighted(view)).toEqual([2, 3, 4]);
    expect(highlightedLines(view.state)).toEqual({ startLine: 2, endLine: 4 });
  });

  it('moves the marks when a new range is set, and removes them when cleared', () => {
    const view = openEditor();
    highlight(view, 2, 4);
    highlight(view, 5, 5);
    expect(highlighted(view)).toEqual([5]);

    view.dispatch({ effects: setRangeHighlight.of(null) });
    expect(highlighted(view)).toEqual([]);
    expect(highlightedLines(view.state)).toBeNull();
  });

  it('adds its class to the editor line and takes nothing else from it', () => {
    const view = openEditor();
    highlight(view, 3, 3);
    const classes = [...view.dom.querySelectorAll('.cm-line')].map((line) => [...line.classList].sort());
    expect(classes[2]).toEqual(['cm-line', 'referenced']);
    expect(classes.filter((_, index) => index !== 2)).toEqual(Array.from({ length: 5 }, () => ['cm-line']));
  });

  it('marks only the lines the document has, whichever way the range overhangs', () => {
    const view = openEditor();
    highlight(view, 5, 40);
    expect(highlighted(view)).toEqual([5, 6]);

    highlight(view, -3, 2);
    expect(highlighted(view)).toEqual([1, 2]);

    highlight(view, 7, 9);
    expect(highlighted(view)).toEqual([]);
  });

  it('marks the same line numbers again when the text changes underneath it', () => {
    const view = openEditor();
    highlight(view, 2, 5);
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: 'a\nb\nc' } });
    expect(highlighted(view)).toEqual([2, 3]);
  });
});

describe('revealLines', () => {
  const scrollTarget = (view: EditorView, line: number) => view.state.doc.line(line).from;

  it('centers the first line of the range in the view', () => {
    const view = openEditor();
    const scroll = vi.spyOn(EditorView, 'scrollIntoView');
    revealLines(view, { startLine: 3, endLine: 5 });
    expect(scroll).toHaveBeenCalledOnce();
    expect(scroll).toHaveBeenCalledWith(scrollTarget(view, 3), { y: 'center' });
  });

  it('means the first or last line of the document for a range that overhangs it', () => {
    const view = openEditor();
    const scroll = vi.spyOn(EditorView, 'scrollIntoView');
    revealLines(view, { startLine: -4, endLine: 2 });
    expect(scroll).toHaveBeenLastCalledWith(scrollTarget(view, 1), { y: 'center' });

    revealLines(view, { startLine: 30, endLine: 50 });
    expect(scroll).toHaveBeenLastCalledWith(scrollTarget(view, 6), { y: 'center' });
  });

  it('opens the folds that hide the range and leaves the others folded', () => {
    const view = openEditor();
    const { doc } = view.state;
    const hiding = { from: doc.line(2).to, to: doc.line(4).to };
    const elsewhere = { from: doc.line(5).to, to: doc.line(6).to };
    view.dispatch({ effects: [foldEffect.of(hiding), foldEffect.of(elsewhere)] });
    expect(foldedRanges(view.state).size).toBe(2);

    revealLines(view, { startLine: 3, endLine: 3 });
    const remaining: { from: number; to: number }[] = [];
    foldedRanges(view.state).between(0, doc.length, (from, to) => {
      remaining.push({ from, to });
    });
    expect(remaining).toEqual([elsewhere]);
  });
});
