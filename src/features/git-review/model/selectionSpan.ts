/**
 * Where the lines a reader picked are on screen, in a diff's frame, so the
 * floating bar can sit against them (design §12.12). The editors know where
 * every line is, drawn or not, so the lines of a long selection that have
 * scrolled out of view still give the bar a place to stand.
 */


import { lastLineOf, type Side } from './anchors';

import type { Span } from './selectionActions';
import type { LineSelection } from '../stores/reviewViewStore';
import type { EditorView } from '@codemirror/view';

/** The lines' edges as `Span` has them, and where the bar's left edge goes: the code's, past the gutters. */
export interface SelectionGeometry extends Span {
  left: number;
  /** The frame's height, which the edges are measured in. */
  frameHeight: number;
}

export const sameGeometry = (a: SelectionGeometry | null, b: SelectionGeometry | null): boolean =>
  a === b ||
  (a !== null &&
    b !== null &&
    Math.round(a.top) === Math.round(b.top) &&
    Math.round(a.bottom) === Math.round(b.bottom) &&
    Math.round(a.left) === Math.round(b.left) &&
    a.frameHeight === b.frameHeight);

const clamp = (value: number, low: number, high: number): number => Math.min(Math.max(value, low), high);

/** The part of the frame's left edge the code starts at, for an editor: its gutters are in the way of the bar. */
function codeLeft(view: EditorView, frame: DOMRect): number {
  const gutters = view.dom.querySelector<HTMLElement>('.cm-gutters')?.offsetWidth ?? 0;
  return view.dom.getBoundingClientRect().left - frame.left + gutters;
}

/**
 * The picked lines' place in `frame`. A version an editor shows is read from
 * the editor; the removed lines of a unified view, which are widgets and not
 * lines of its document, from the rows that are painted as picked (so only the
 * part of them that is drawn). `null` when neither has the lines.
 */
export function selectionGeometry(
  editors: ReadonlyArray<{ view: EditorView; side: Side }>,
  selection: LineSelection,
  frame: HTMLElement,
): SelectionGeometry | null {
  const box = frame.getBoundingClientRect();
  const editor = editors.find((candidate) => candidate.side === selection.side);
  if (editor) {
    const { view } = editor;
    const { doc } = view.state;
    if (doc.lines === 0) return null;
    const first = doc.line(clamp(selection.startLine, 1, doc.lines));
    const last = doc.line(clamp(lastLineOf(selection), 1, doc.lines));
    return {
      top: view.documentTop + view.lineBlockAt(first.from).top - box.top,
      bottom: view.documentTop + view.lineBlockAt(last.from).bottom - box.top,
      left: codeLeft(view, box),
      frameHeight: frame.clientHeight,
    };
  }
  const rows = [...frame.querySelectorAll('.cm-deletedLine.cm-review-selected')];
  const [firstRow] = rows;
  const lastRow = rows[rows.length - 1];
  const view = editors[0]?.view;
  if (!firstRow || !lastRow || !view) return null;
  return {
    top: firstRow.getBoundingClientRect().top - box.top,
    bottom: lastRow.getBoundingClientRect().bottom - box.top,
    left: codeLeft(view, box),
    frameHeight: frame.clientHeight,
  };
}
