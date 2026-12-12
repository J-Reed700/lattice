/**
 * The round's lines against the lines of the editor the reader is typing in
 * (design §12.13). Everything the page holds about the head's lines (where a
 * discussion sits, which lines are picked, what a gutter marks) is in the
 * round's numbering, which is the backend's. Once the reader inserts or
 * removes a line the editor's numbering is another, and each side has to be
 * read through the other.
 *
 * The lens is a change set kept by the editor, from the round's head text to
 * what the editor holds now: it grows with every edit. The round's line `n` is
 * the editor's line where the start of `n` has gone, and the editor's line is
 * the round's by the same change set run backwards. A line the reader typed
 * has no line of the round, so it stands for the one it was typed at; a line
 * the reader removed stands for the line that took its place.
 *
 * What the editor itself holds in lines (a picked range, the blocks between
 * lines) is carried through each edit here too, so it stays on its text
 * between the page's own updates.
 */

import { diff } from '@codemirror/merge';
import { ChangeSet, EditorState, StateField, type Extension, type Text } from '@codemirror/state';

import { selectedLines, setLineSelection, type LineRange } from '@/lib/code/lineSelection';

import { sameRange, type PlacedBlock } from './anchors';

interface Reading {
  /** The round's head text, as the editor first showed it. */
  original: Text;
  /** From `original` to what the editor holds. */
  changes: ChangeSet;
  /** From what the editor holds back to `original`. */
  inverse: ChangeSet;
}

export interface EditLens {
  /** Put in the head's editor: it keeps the change set, and moves a picked range with each edit. */
  extension: Extension;
  /** Whether the editor's lines are no longer the round's. */
  edited: (state: EditorState) => boolean;
  /** A line of the round's head text as a line of the editor. */
  toEditor: (state: EditorState, line: number) => number;
  /** A line of the editor as a line of the round's head text. */
  toRound: (state: EditorState, line: number) => number;
  rangeToEditor: (state: EditorState, range: LineRange) => LineRange;
  rangeToRound: (state: EditorState, range: LineRange) => LineRange;
  /** Blocks placed by the round's line numbers, as they are in the editor now. */
  blocks: (state: EditorState, blocks: readonly PlacedBlock[]) => PlacedBlock[];
}

const clamp = (value: number, low: number, high: number): number => Math.min(Math.max(value, low), high);

/** The change set from one text to another, by the merge package's own diff. */
function between(original: string, text: string): ChangeSet {
  if (original === text) return ChangeSet.empty(original.length);
  return ChangeSet.of(
    diff(original, text).map((change) => ({ from: change.fromA, to: change.toA, insert: text.slice(change.fromB, change.toB) })),
    original.length,
  );
}

/** The line of `to` that the start of `line` of `from` has gone to under `changes`. */
function lineThrough(from: Text, to: Text, changes: ChangeSet, line: number): number {
  const start = from.line(clamp(line, 1, from.lines)).from;
  return to.lineAt(changes.mapPos(start, 1)).number;
}

/** A run of lines, its first line by where that line starts and its last by where that line ends, so text typed beside it is not in it. */
function rangeThrough(from: Text, to: Text, changes: ChangeSet, range: LineRange): LineRange {
  const startLine = lineThrough(from, to, changes, range.startLine);
  const end = from.line(clamp(range.endLine, 1, from.lines)).to;
  return { startLine, endLine: Math.max(startLine, to.lineAt(changes.mapPos(end, -1)).number) };
}

/**
 * A lens for an editor that starts from `initial` over a round whose head text
 * is `original`. Both are what the editor's own document holds, as `\n` text.
 */
export function createEditLens(original: string, initial: string): EditLens {
  const reading = (changes: ChangeSet, source: Text): Reading => ({ original: source, changes, inverse: changes.invert(source) });

  const field = StateField.define<Reading>({
    create: (state) => {
      // The round's text, as a document with the editor's own line separator.
      const source = state.toText(original);
      return reading(between(original, initial), source);
    },
    update: (current, transaction) =>
      transaction.docChanged ? reading(current.changes.compose(transaction.changes), current.original) : current,
  });

  const edited = (state: EditorState): boolean => !state.field(field).changes.empty;

  const toEditor = (state: EditorState, line: number): number => {
    const { original: source, changes } = state.field(field);
    return lineThrough(source, state.doc, changes, line);
  };

  const toRound = (state: EditorState, line: number): number => {
    const { original: source, inverse } = state.field(field);
    return lineThrough(state.doc, source, inverse, line);
  };

  return {
    extension: [
      field,
      // A picked range follows its text through each edit, instead of staying at the same line numbers.
      EditorState.transactionExtender.of((transaction) => {
        const picked = transaction.docChanged ? selectedLines(transaction.startState) : null;
        if (!picked) return null;
        const moved = rangeThrough(transaction.startState.doc, transaction.newDoc, transaction.changes, picked);
        return sameRange(moved, picked) ? null : { effects: setLineSelection.of(moved) };
      }),
    ],
    edited,
    toEditor,
    toRound,
    rangeToEditor: (state, range) => {
      const { original: source, changes } = state.field(field);
      return rangeThrough(source, state.doc, changes, range);
    },
    rangeToRound: (state, range) => {
      const { original: source, inverse } = state.field(field);
      return rangeThrough(state.doc, source, inverse, range);
    },
    blocks: (state, blocks) =>
      edited(state)
        ? blocks.map((block) => ({
            ...block,
            line: toEditor(state, block.line),
            marks: block.marks.map((mark) => toEditor(state, mark)),
          }))
        : [...blocks],
  };
}
