/**
 * Picking lines by selecting their text with the pointer (design §12.3), as
 * the line numbers pick them.
 */

import { ViewPlugin, type EditorView, type ViewUpdate } from '@codemirror/view';

import type { LineRange } from '@/lib/code/lineSelection';

import type { Extension } from '@codemirror/state';

/**
 * Text picked with the pointer picks its lines, as the line numbers do. The pick is made when the pointer is let go,
 * and the window hears that wherever it happens: a drag can end over another column or outside the window, which
 * the editor itself never hears.
 */
export function textPicking(pick: (range: LineRange) => void): Extension {
  return ViewPlugin.fromClass(
    class {
      private readonly controller = new AbortController();
      /** Whether the pointer made the selection and has not been let go since. */
      private dragging = false;

      constructor(private readonly view: EditorView) {
        window.addEventListener('mouseup', () => this.release(), { signal: this.controller.signal });
        // A release over another window is never heard.
        window.addEventListener(
          'blur',
          () => {
            this.dragging = false;
          },
          { signal: this.controller.signal },
        );
      }

      update(update: ViewUpdate) {
        if (update.selectionSet && update.transactions.some((transaction) => transaction.isUserEvent('select.pointer'))) {
          this.dragging = true;
        }
      }

      destroy() {
        this.controller.abort();
      }

      private release() {
        if (!this.dragging) return;
        this.dragging = false;
        const { from, to, empty } = this.view.state.selection.main;
        if (empty) return;
        const startLine = this.view.state.doc.lineAt(from).number;
        const endLine = this.view.state.doc.lineAt(to);
        // A drag that ends at the very start of a line has not picked that line.
        pick({ startLine, endLine: endLine.number > startLine && to === endLine.from ? endLine.number - 1 : endLine.number });
      }
    },
  );
}
