import { foldedRanges, unfoldEffect } from '@codemirror/language';
import { RangeSetBuilder, StateEffect, StateField, type EditorState, type Extension, type Text } from '@codemirror/state';
import { Decoration, EditorView, type DecorationSet } from '@codemirror/view';

/** Lines of a document, 1-based and inclusive. */
export interface LineRange {
  startLine: number;
  endLine: number;
}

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

/**
 * A line decoration on each line of `range` that the document has, leaving out
 * the lines of `except`. The range is by line number, so the marks are rebuilt
 * from it whenever the document changes.
 */
export function lineMarks(doc: Text, range: LineRange | null, mark: Decoration, except: LineRange | null = null): DecorationSet {
  if (!range) return Decoration.none;
  const builder = new RangeSetBuilder<Decoration>();
  const last = Math.min(range.endLine, doc.lines);
  for (let line = Math.max(1, range.startLine); line <= last; line += 1) {
    if (except && line >= except.startLine && line <= except.endLine) continue;
    const { from } = doc.line(line);
    builder.add(from, from, mark);
  }
  return builder.finish();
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
