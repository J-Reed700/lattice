import { StateEffect, StateField, type EditorState, type Extension } from '@codemirror/state';
import { Decoration, EditorView, lineNumbers, ViewPlugin } from '@codemirror/view';

import { lineMarks, type LineRange } from './lineRange';

export type { LineRange };

/**
 * Sets the selected lines, or clears them with `null`. The selection is the
 * owner's to keep: this is how it reaches the editor, and it is never reported
 * back through `onSelect`, which speaks only for the reader's own picks.
 */
export const setLineSelection = StateEffect.define<LineRange | null>();

const lineSelectionField = StateField.define<LineRange | null>({
  create: () => null,
  update(range, transaction) {
    let next = range;
    for (const effect of transaction.effects) {
      if (effect.is(setLineSelection)) next = effect.value;
    }
    return next;
  },
});

/** The lines the editor shows as selected now, or `null` when none are. */
export function selectedLines(state: EditorState): LineRange | null {
  return state.field(lineSelectionField, false) ?? null;
}

/**
 * The window listeners of a drag in progress, kept per editor so that closing
 * the editor mid-drag takes them off the window.
 */
const dragPlugin = ViewPlugin.fromClass(
  class {
    controller: AbortController | null = null;

    destroy() {
      this.controller?.abort();
    }
  },
);

const lineAt = (view: EditorView, clientY: number) =>
  view.state.doc.lineAt(view.lineBlockAtHeight(clientY - view.documentTop).from).number;

export interface LineSelectionOptions {
  /**
   * The lines the reader picked, or `null` when they cleared the pick. Called
   * for clicks and drags in the gutter only, never for `setLineSelection`.
   */
  onSelect: (_range: LineRange | null) => void;
  /** The class given to each selected line, for the view's own stylesheet. */
  className: string;
  /**
   * Lines the editor shows another way, as a field of the range they cover
   * (`rangeHighlightField`, say). A selected line inside it is left unmarked,
   * and is marked again when the range moves off it. Without one, every
   * selected line is marked.
   */
  exclude?: StateField<LineRange | null>;
}

/**
 * Picking lines by their numbers: click a number to pick its line, shift-click
 * to extend from the start of what is picked, drag across numbers to pick a
 * run, click the one picked line to clear it.
 *
 * The editor does not keep the pick itself. Each pick goes to `onSelect`, and
 * the lines shown, and the start a shift-click extends from, are what
 * `setLineSelection` last set. The owner can refuse or reshape a pick, and the
 * editor shows what the owner settled on.
 *
 * It adds the line-number gutter. Another `lineNumbers(...)` in the same
 * editor (a number format, say) merges with it.
 */
export function lineSelection({ onSelect, className, exclude }: LineSelectionOptions): Extension {
  const mark = Decoration.line({ class: className });
  return [
    lineSelectionField,
    dragPlugin,
    EditorView.decorations.compute(exclude ? [lineSelectionField, exclude, 'doc'] : [lineSelectionField, 'doc'], (state) =>
      lineMarks(state.doc, selectedLines(state), mark, exclude ? (state.field(exclude, false) ?? null) : null),
    ),
    lineNumbers({
      domEventHandlers: {
        mousedown(view, block, event) {
          const mouse = event as MouseEvent;
          const drag = view.plugin(dragPlugin);
          if (mouse.button !== 0 || !drag) return false;
          mouse.preventDefault();
          // A drag whose mouse-up was lost is over by now, whatever this press does.
          drag.controller?.abort();
          const line = view.state.doc.lineAt(block.from).number;
          const existing = selectedLines(view.state);
          const anchor = mouse.shiftKey && existing ? existing.startLine : line;
          const pick = (to: number) => onSelect({ startLine: Math.min(anchor, to), endLine: Math.max(anchor, to) });
          // A plain click on the only selected line clears it.
          if (!mouse.shiftKey && existing?.startLine === line && existing.endLine === line) {
            onSelect(null);
            return true;
          }
          pick(line);
          const controller = new AbortController();
          drag.controller = controller;
          // Only a move onto another line changes the pick; the owner hears of that.
          let over = line;
          window.addEventListener(
            'mousemove',
            (next) => {
              const now = lineAt(view, next.clientY);
              if (now === over) return;
              over = now;
              pick(now);
            },
            { signal: controller.signal },
          );
          // A release over another window or a switch away never sends the mouse-up.
          window.addEventListener('mouseup', () => controller.abort(), { signal: controller.signal });
          window.addEventListener('blur', () => controller.abort(), { signal: controller.signal });
          return true;
        },
      },
    }),
  ];
}
