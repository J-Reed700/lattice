/**
 * Picking the removed lines of a unified diff (design §12.3). In a unified view
 * the removed lines are widgets between the head's lines, with no line numbers
 * of their own, so the line-number gutter cannot pick them: this reads clicks
 * on their rows instead, and paints the pick back on them.
 */

import { getChunks, getOriginalDoc } from '@codemirror/merge';
import { StateEffect, StateField, type Extension } from '@codemirror/state';
import { ViewPlugin, type EditorView, type ViewUpdate } from '@codemirror/view';

import type { LineRange } from '@/lib/code/lineSelection';

import { headPositionOf } from './anchors';

/** The class a picked line or row carries. */
export const SELECTED = 'cm-review-selected';

/** Sets the removed lines picked (by line of the old text) in a unified view, or clears them. */
export const setRemovedLines = StateEffect.define<LineRange | null>();

export const removedLines = StateField.define<LineRange | null>({
  create: () => null,
  update(range, transaction) {
    let next = range;
    for (const effect of transaction.effects) if (effect.is(setRemovedLines)) next = effect.value;
    return next;
  },
});

/**
 * The rows of a removed chunk's widget, each with the line of the old text it
 * shows. The package draws a block of more than 2,000 lines as its first 1,000,
 * a "more lines" button and its last 1,000 (until the button is pressed), so
 * rows before the button count up from the chunk's first line and the rows
 * after it count down from its last. A row that does not show the line it comes
 * to (the package builds that gap wrongly for a chunk that is not at the top of
 * the file) is left out, and so is never picked.
 */
function removedRows(view: EditorView, widget: Element): Array<{ row: Element; line: number }> {
  const at = view.posAtDOM(widget);
  const chunk = getChunks(view.state)?.chunks.find((candidate) => candidate.fromB === at && candidate.fromA < candidate.toA);
  if (!chunk) return [];
  const original = getOriginalDoc(view.state);
  const first = original.lineAt(chunk.fromA).number;
  const last = original.lineAt(chunk.endA).number;
  const parts = Array.from(widget.querySelectorAll('.cm-deletedLine, .cm-collapsedLines'));
  const rows = parts.filter((part) => part.classList.contains('cm-deletedLine'));
  const gap = parts.findIndex((part) => part.classList.contains('cm-collapsedLines'));
  const before = gap < 0 ? rows.length : gap;
  return rows.flatMap((row, index) => {
    const line = index < before ? first + index : last - (rows.length - 1 - index);
    return line >= first && line <= last && original.line(line).text === row.textContent ? [{ row, line }] : [];
  });
}

/**
 * Picking removed lines in a unified view, where they are widgets between the
 * head's lines and have no line numbers: a click on one picks its line,
 * shift-click extends from the one picked, and a click on the one picked clears
 * it. Like the line-number gutter it only reports; the owner paints the pick
 * back with `setRemovedLines`. A drag across text is a copy, not a pick.
 */
export function removedPicking(pick: (range: LineRange | null) => void): Extension {
  const plugin = ViewPlugin.fromClass(
    class {
      private readonly controller = new AbortController();

      constructor(private readonly view: EditorView) {
        view.contentDOM.addEventListener('click', (event) => this.click(event), { signal: this.controller.signal });
        this.schedulePaint();
      }

      update(update: ViewUpdate) {
        // Widgets are built as they scroll into view or a folded run opens, and the pick changes by effect.
        if (update.docChanged || update.viewportChanged || update.transactions.some((tr) => tr.effects.length > 0)) {
          this.schedulePaint();
        }
      }

      destroy() {
        this.controller.abort();
      }

      /** After the update, when the widgets it makes are in the page. */
      private schedulePaint() {
        this.view.requestMeasure({ key: this, read: () => null, write: () => this.paint() });
      }

      private paint() {
        const range = this.view.state.field(removedLines);
        for (const widget of this.view.contentDOM.querySelectorAll('.cm-deletedChunk')) {
          for (const { row, line } of removedRows(this.view, widget)) {
            row.classList.toggle(SELECTED, Boolean(range && line >= range.startLine && line <= range.endLine));
          }
        }
      }

      private click(event: MouseEvent) {
        const target = event.target instanceof Element ? event.target.closest('.cm-deletedLine') : null;
        const widget = target?.closest('.cm-deletedChunk');
        const text = this.view.contentDOM.ownerDocument.getSelection();
        if (!target || !widget || event.button !== 0 || (text && !text.isCollapsed)) return;
        const line = removedRows(this.view, widget).find(({ row }) => row === target)?.line;
        if (line === undefined) return;
        const current = this.view.state.field(removedLines);
        if (!event.shiftKey && current?.startLine === line && current.endLine === line) {
          pick(null);
          return;
        }
        const anchor = event.shiftKey && current ? current.startLine : line;
        pick({ startLine: Math.min(anchor, line), endLine: Math.max(anchor, line) });
      }
    },
  );
  return [removedLines, plugin];
}

/**
 * The line of a unified view's editor that a line of the old text is shown at. The editor holds the new text alone,
 * with the old text's lines as removed lines above the new ones they were changed into, so the old line is found by
 * where it sits among them.
 */
export function lineOfOld(view: EditorView, line: number): number {
  const original = getOriginalDoc(view.state);
  const chunks = getChunks(view.state)?.chunks ?? [];
  const posA = original.line(Math.min(Math.max(line, 1), original.lines)).from;
  const posB = Math.min(headPositionOf(chunks, posA), view.state.doc.length);
  return view.state.doc.lineAt(posB).number;
}
