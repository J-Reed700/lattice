import { unifiedMergeView } from '@codemirror/merge';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { BlockHost, blockPosition, foldedRuns, inlineBlocks, setInlineBlocks, unfoldAround } from '../inlineBlocks';

import type { NoteInfo, PlacedBlock } from '../anchors';

const note: NoteInfo = { tone: 'open', label: 'Discussion, 1 comment, open. Press to fold it.', count: 1, folded: false };
const placed = (over: Partial<PlacedBlock> & { key: string }): PlacedBlock => ({
  line: 1,
  above: false,
  ghost: false,
  marks: [],
  note: null,
  ...over,
});

const views: EditorView[] = [];
afterEach(() => {
  for (const view of views.splice(0)) view.destroy();
});

function editor(doc = 'one\ntwo\nthree\nfour\n') {
  const handlers = { onContainers: vi.fn(), onToggle: vi.fn(), onAdd: vi.fn() };
  const host = new BlockHost(handlers);
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc, extensions: [inlineBlocks('head', host)] }),
  });
  views.push(view);
  return { view, host, ...handlers };
}

const blockEl = (key: string) => document.querySelector<HTMLElement>(`[data-review-block="${key}"]`);

describe('a block', () => {
  it('is an element after the last line it is under, which the owner is told of', () => {
    const { view, onContainers } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2 })]) });
    const element = blockEl('d1');
    expect(element).toHaveClass('cm-review-block');
    expect(element?.previousElementSibling).toHaveTextContent('two');
    expect(element?.nextElementSibling).toHaveTextContent('three');
    expect(onContainers).toHaveBeenLastCalledWith(new Map([['d1', element]]));
    expect(blockPosition(view.state, 'd1')).toBe(view.state.doc.line(2).to);
  });

  it('is told of again when the block goes, and is no longer anywhere', () => {
    const { view, onContainers } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2 })]) });
    view.dispatch({ effects: setInlineBlocks.of([]) });
    expect(blockEl('d1')).toBeNull();
    expect(onContainers).toHaveBeenLastCalledWith(new Map());
    expect(blockPosition(view.state, 'd1')).toBeNull();
  });

  it('is kept, and not made again, while it stays where it is', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2 })]) });
    const first = blockEl('d1');
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2, marks: [2], note })]) });
    expect(blockEl('d1')).toBe(first);
  });

  it('keeps the order blocks at one line were given in', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'a', line: 3 }), placed({ key: 'b', line: 3 })]) });
    expect(blockEl('a')?.nextElementSibling).toBe(blockEl('b'));
    expect(blockEl('b')?.previousElementSibling).toBe(blockEl('a'));
  });

  it('is a stand-in, not a place for content, when it is a ghost', () => {
    const { view, onContainers } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2, ghost: true })]) });
    expect(document.querySelector('.cm-review-ghost')?.previousElementSibling).toHaveTextContent('two');
    expect(document.querySelector('.cm-review-block')).toBeNull();
    expect(onContainers).not.toHaveBeenCalled();
    expect(blockPosition(view.state, 'd1')).toBeNull();
  });

  it('follows a line that is clamped into the document', () => {
    const { view } = editor('a\nb\n');
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'far', line: 99 })]) });
    expect(blockPosition(view.state, 'far')).toBe(view.state.doc.length);
  });
});

describe('the gutter', () => {
  it('marks the lines of a discussion, the first with how many comments it holds', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 3, marks: [2, 3], note: { ...note, count: 3 } })]) });
    const marks = Array.from(document.querySelectorAll<HTMLElement>('.cm-review-note'));
    expect(marks).toHaveLength(2);
    expect(marks[0]).toHaveClass('cm-review-note--first', 'cm-review-note--open');
    expect(marks[0]).toHaveTextContent('3');
    expect(marks[1]).not.toHaveClass('cm-review-note--first');
    expect(marks[1]?.textContent).toBe('');
    expect(marks[0]?.dataset.notes).toBe('d1');
    expect(marks[0]).toHaveAttribute('aria-label', note.label);
    expect(marks[0]).toHaveAttribute('aria-expanded', 'true');
  });

  it('says a folded discussion is folded, and draws a draft or a resolved one in its own tone', () => {
    const { view } = editor();
    view.dispatch({
      effects: setInlineBlocks.of([
        placed({ key: 'd1', line: 1, marks: [1], note: { ...note, tone: 'resolved', folded: true } }),
        placed({ key: 'd2', line: 2, marks: [2], note: { ...note, tone: 'draft' } }),
      ]),
    });
    const [resolved, draft] = Array.from(document.querySelectorAll<HTMLElement>('.cm-review-note'));
    expect(resolved).toHaveClass('cm-review-note--resolved');
    expect(resolved).toHaveAttribute('aria-expanded', 'false');
    expect(draft).toHaveClass('cm-review-note--draft');
  });

  it('shares one marker between discussions on a line', () => {
    const { view } = editor();
    view.dispatch({
      effects: setInlineBlocks.of([
        placed({ key: 'd1', line: 2, marks: [2], note }),
        placed({ key: 'd2', line: 2, marks: [2], note }),
      ]),
    });
    const marks = document.querySelectorAll<HTMLElement>('.cm-review-note');
    expect(marks).toHaveLength(1);
    expect(marks[0]?.dataset.notes).toBe('d1 d2');
    expect(marks[0]).toHaveAttribute('aria-label', '2 discussions on this line');
    expect(marks[0]).toHaveTextContent('2');
  });

  it('folds or unfolds the discussions of a marker that is pressed', () => {
    const { view, onToggle, onAdd } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2, marks: [2], note })]) });
    fireEvent.click(document.querySelector('.cm-review-note')!);
    expect(onToggle).toHaveBeenCalledWith(['d1']);
    expect(onAdd).not.toHaveBeenCalled();
  });

  it('reports the line of a gutter element that is pressed, and the version the editor shows', () => {
    const { view, onToggle, onAdd } = editor();
    const block = view.lineBlockAt(view.state.doc.line(3).from);
    const spy = vi.spyOn(view, 'lineBlockAtHeight').mockReturnValue(block);
    const elements = view.dom.querySelectorAll('.cm-review-notes .cm-gutterElement');
    fireEvent.click(elements[elements.length - 1]!);
    spy.mockRestore();
    expect(onAdd).toHaveBeenCalledWith('head', 3);
    expect(onToggle).not.toHaveBeenCalled();
  });
});

describe('folded runs of unchanged lines', () => {
  const numbered = (count: number, replaced: Record<number, string> = {}) =>
    Array.from({ length: count }, (_value, index) => `${replaced[index + 1] ?? `statement_${String(index + 1).padStart(2, '0')}`}\n`).join('');
  const base = numbered(30);
  const head = numbered(30, { 1: 'changed_01' });

  function merged() {
    const view = new EditorView({
      parent: document.body,
      state: EditorState.create({
        doc: head,
        extensions: [unifiedMergeView({ original: base, mergeControls: false, collapseUnchanged: { margin: 3, minSize: 4 } })],
      }),
    });
    views.push(view);
    return view;
  }

  it('are worked out as the merge view folds them: what follows the change, less the margin', () => {
    const view = merged();
    expect(document.querySelector('.cm-collapsedLines')).toHaveTextContent('27 unchanged lines');
    // The head has a last empty line after its final line break.
    expect(foldedRuns(view.state, 3, 4)).toEqual([{ at: view.state.doc.line(5).from, from: 5, to: 31 }]);
  });

  it('are opened where a line is in them, and left folded where none is', () => {
    const view = merged();
    unfoldAround([{ view, lines: [2, 4] }], 3, 4);
    expect(document.querySelector('.cm-collapsedLines')).not.toBeNull();
    unfoldAround([{ view, lines: [20] }], 3, 4);
    expect(document.querySelector('.cm-collapsedLines')).toBeNull();
  });

  it('are none for an editor that is no merge view', () => {
    const { view } = editor();
    expect(foldedRuns(view.state, 3, 4)).toEqual([]);
    expect(() => unfoldAround([{ view, lines: [1] }], 3, 4)).not.toThrow();
  });
});

describe('blocks while the text is typed in', () => {
  it('stay under their lines when a line is inserted above them, and their gutter marks with them', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2, marks: [2], note })]) });
    view.dispatch({ changes: { from: 0, insert: 'zero\n' } });
    expect(blockEl('d1')?.previousElementSibling).toHaveTextContent('two');
    expect(blockPosition(view.state, 'd1')).toBe(view.state.doc.line(3).to);
    // The marker moved with its line: the last elements of the notes gutter are the document's lines, in order.
    const elements = Array.from(view.dom.querySelectorAll('.cm-review-notes .cm-gutterElement'));
    const lineElements = elements.slice(elements.length - view.state.doc.lines);
    expect(lineElements.findIndex((element) => element.querySelector('.cm-review-note') !== null) + 1).toBe(3);
  });

  it('stay with their line when text is typed at its end, and when a line is begun after it', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 2 })]) });
    view.dispatch({ changes: { from: view.state.doc.line(2).to, insert: ' more' } });
    expect(blockEl('d1')?.previousElementSibling).toHaveTextContent('two more');
    view.dispatch({ changes: { from: view.state.doc.line(2).to, insert: '\n' } });
    expect(blockPosition(view.state, 'd1')).toBe(view.state.doc.line(2).to);
    expect(blockEl('d1')?.previousElementSibling).toHaveTextContent('two more');
  });

  it('go up with the line when a line above is removed', () => {
    const { view } = editor();
    view.dispatch({ effects: setInlineBlocks.of([placed({ key: 'd1', line: 3 })]) });
    view.dispatch({ changes: { from: 0, to: view.state.doc.line(2).from } });
    expect(blockEl('d1')?.previousElementSibling).toHaveTextContent('three');
    expect(blockPosition(view.state, 'd1')).toBe(view.state.doc.line(2).to);
  });
});
