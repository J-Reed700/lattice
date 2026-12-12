import { foldedRanges, unfoldEffect } from '@codemirror/language';
import { StateEffect, StateField, type EditorState, type Extension } from '@codemirror/state';
import { Decoration, EditorView } from '@codemirror/view';

import { lineMarks, type LineRange } from './lineRange';

export type { LineRange };

/** Sets the highlighted lines, or clears them with `null`. */
export const setRangeHighlight = StateEffect.define<LineRange | null>();

/** The lines an editor highlights; change it with `setRangeHighlight`. */
export const rangeHighlightField = StateField.define<LineRange | null>({
  create: () => null,
  update(range, transaction) {
    let next = range;
    for (const effect of transaction.effects) {
      if (effect.is(setRangeHighlight)) next = effect.value;
    }
    return next;
  },
});

/** The lines the editor highlights now, or `null` when none are. */
export function highlightedLines(state: EditorState): LineRange | null {
  return state.field(rangeHighlightField, false) ?? null;
}

export interface RangeHighlightOptions {
  /** The class given to each highlighted line, for the view's own stylesheet. */
  className: string;
}

/**
 * Highlights a range of lines, for the lines a reference points at. The range
 * starts empty: set it with `setRangeHighlight` and scroll to it with
 * `revealLines`.
 */
export function rangeHighlight({ className }: RangeHighlightOptions): Extension {
  const mark = Decoration.line({ class: className });
  return [
    rangeHighlightField,
    EditorView.decorations.compute([rangeHighlightField, 'doc'], (state) => lineMarks(state.doc, highlightedLines(state), mark)),
  ];
}

/**
 * Scrolls the lines to the middle of the view, opening any fold that hides them.
 * Lines past either end of the document mean its first or last line.
 */
export function revealLines(view: EditorView, range: LineRange): void {
  const { doc } = view.state;
  const first = doc.line(Math.min(Math.max(1, range.startLine), doc.lines));
  const last = doc.line(Math.min(Math.max(first.number, range.endLine), doc.lines));
  const effects: StateEffect<unknown>[] = [];
  foldedRanges(view.state).between(first.from, last.to, (from, to) => {
    effects.push(unfoldEffect.of({ from, to }));
  });
  effects.push(EditorView.scrollIntoView(first.from, { y: 'center' }));
  view.dispatch({ effects });
}
