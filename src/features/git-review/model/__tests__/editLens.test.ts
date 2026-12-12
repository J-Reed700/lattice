import { EditorState, type ChangeSpec } from '@codemirror/state';
import { describe, expect, it } from 'vitest';

import { lineSelection, selectedLines, setLineSelection } from '@/lib/code/lineSelection';

import { createEditLens } from '../editLens';

import type { PlacedBlock } from '../anchors';

// Four lines; `one` starts at 0, `two` at 4, `three` at 8, `four` at 14.
const ROUND = 'one\ntwo\nthree\nfour\n';

/** An editor's state over the round's text, typed in through `edit`. */
function typing(initial = ROUND, round = ROUND) {
  const lens = createEditLens(round, initial);
  let state = EditorState.create({
    doc: initial,
    extensions: [EditorState.lineSeparator.of('\n'), lineSelection({ onSelect: () => undefined, className: 'picked' }), lens.extension],
  });
  return {
    lens,
    get state() {
      return state;
    },
    edit: (changes: ChangeSpec) => {
      state = state.update({ changes }).state;
    },
    pick: (startLine: number, endLine: number) => {
      state = state.update({ effects: setLineSelection.of({ startLine, endLine }) }).state;
    },
  };
}

const block = (over: Partial<PlacedBlock> = {}): PlacedBlock => ({ key: 'd1', line: 3, above: false, ghost: false, marks: [2, 3], note: null, ...over });

describe('lines before anything is typed', () => {
  it('are the round’s own, both ways', () => {
    const { lens, state } = typing();
    expect(lens.edited(state)).toBe(false);
    expect([1, 2, 3, 4].map((line) => lens.toEditor(state, line))).toEqual([1, 2, 3, 4]);
    expect([1, 2, 3, 4].map((line) => lens.toRound(state, line))).toEqual([1, 2, 3, 4]);
  });
});

describe('lines after the reader has typed', () => {
  it('move down when a line is inserted above them, and the inserted line stands for the one it was typed at', () => {
    const typed = typing();
    typed.edit({ from: 0, insert: 'zero\n' });
    const { lens, state } = typed;
    expect(lens.edited(state)).toBe(true);
    expect([1, 2, 3, 4].map((line) => lens.toEditor(state, line))).toEqual([2, 3, 4, 5]);
    expect([2, 3, 4, 5].map((line) => lens.toRound(state, line))).toEqual([1, 2, 3, 4]);
    expect(lens.toRound(state, 1)).toBe(1);
  });

  it('stay where they are when text is typed at the end of the line, or a line is begun after it', () => {
    const typed = typing();
    typed.edit({ from: 7, insert: ' more' });
    expect(typed.lens.toEditor(typed.state, 3)).toBe(3);
    const broken = typing();
    // Enter at the end of `two`: `two` keeps its line, and `three` is pushed down.
    broken.edit({ from: 7, insert: '\n' });
    expect(broken.lens.toEditor(broken.state, 2)).toBe(2);
    expect(broken.lens.toEditor(broken.state, 3)).toBe(4);
  });

  it('move up when a line is removed above them, and a removed line stands for the one that took its place', () => {
    const typed = typing();
    typed.edit({ from: 4, to: 8 });
    expect(typed.state.doc.toString()).toBe('one\nthree\nfour\n');
    expect([1, 2, 3, 4].map((line) => typed.lens.toEditor(typed.state, line))).toEqual([1, 2, 2, 3]);
  });

  it('follow several edits, each through the last', () => {
    const typed = typing();
    typed.edit({ from: 0, insert: 'a\nb\n' });
    typed.edit({ from: 0, insert: 'c\n' });
    expect(typed.lens.toEditor(typed.state, 1)).toBe(4);
    expect(typed.lens.toRound(typed.state, 4)).toBe(1);
  });

  it('are the round’s through a draft the editor started from, which is the round’s text with other text in it', () => {
    const { lens, state } = typing('one\nnew\ntwo\nthree\nfour\n');
    expect(lens.edited(state)).toBe(true);
    expect([1, 2, 3, 4].map((line) => lens.toEditor(state, line))).toEqual([1, 3, 4, 5]);
    expect([1, 3, 4, 5].map((line) => lens.toRound(state, line))).toEqual([1, 2, 3, 4]);
  });
});

describe('runs of lines', () => {
  it('move with the text, and keep to their lines when text is typed beside them', () => {
    const typed = typing();
    typed.edit({ from: 0, insert: 'zero\n' });
    expect(typed.lens.rangeToEditor(typed.state, { startLine: 2, endLine: 3 })).toEqual({ startLine: 3, endLine: 4 });
    expect(typed.lens.rangeToRound(typed.state, { startLine: 3, endLine: 4 })).toEqual({ startLine: 2, endLine: 3 });

    // Enter at the end of the run's last line does not take the new line into the run.
    const beside = typing();
    beside.edit({ from: 13, insert: '\n' });
    expect(beside.lens.rangeToEditor(beside.state, { startLine: 2, endLine: 3 })).toEqual({ startLine: 2, endLine: 3 });
  });

  it('stay a run of at least one line when what they held is removed', () => {
    const typed = typing();
    typed.edit({ from: 4, to: 14 });
    const range = typed.lens.rangeToEditor(typed.state, { startLine: 2, endLine: 3 });
    expect(range.endLine).toBeGreaterThanOrEqual(range.startLine);
  });

  it('are carried through each edit by the editor itself, for a range it holds picked', () => {
    const typed = typing();
    typed.pick(3, 3);
    typed.edit({ from: 0, insert: 'zero\n' });
    expect(selectedLines(typed.state)).toEqual({ startLine: 4, endLine: 4 });
    typed.edit({ from: 0, to: 5 });
    expect(selectedLines(typed.state)).toEqual({ startLine: 3, endLine: 3 });
  });

  it('are left alone when the edit does not move them', () => {
    const typed = typing();
    typed.pick(1, 2);
    typed.edit({ from: 14, insert: 'x' });
    expect(selectedLines(typed.state)).toEqual({ startLine: 1, endLine: 2 });
  });
});

describe('blocks placed by the round’s lines', () => {
  it('are given as they are while nothing is typed', () => {
    const { lens, state } = typing();
    expect(lens.blocks(state, [block()])).toEqual([block()]);
  });

  it('go to the editor’s lines, their gutter marks too', () => {
    const typed = typing();
    typed.edit({ from: 0, insert: 'zero\n' });
    expect(typed.lens.blocks(typed.state, [block(), block({ key: 'above', line: 1, above: true, marks: [] })])).toEqual([
      block({ line: 4, marks: [3, 4] }),
      block({ key: 'above', line: 2, above: true, marks: [] }),
    ]);
  });
});
