/**
 * Picking lines by selecting their text with the pointer, as the line numbers
 * pick them. Shared by Explorer and Review.
 */

import { EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view';

import type { LineRange } from './lineRange';
import type { EditorState, Extension, Text } from '@codemirror/state';

/** Minimum pointer travel (px) before a non-multi-click mousedown/mouseup counts as a drag. */
const DRAG_THRESHOLD_PX = 3;

const inInlineBlock = (node: Node): boolean => {
  const element = node instanceof Element ? node : node.parentElement;
  return Boolean(element?.closest('.cm-inline-block'));
};

/** Converts non-empty document offsets to a 1-based inclusive line range. */
export function lineRangeForPositions(doc: Text, from: number, to: number): LineRange | null {
  if (from === to) return null;
  const start = Math.min(from, to);
  const end = Math.max(from, to);
  const startLine = doc.lineAt(start).number;
  const endLine = doc.lineAt(end);
  // A drag that ends at the very start of a line has not picked that line.
  return {
    startLine,
    endLine: endLine.number > startLine && end === endLine.from ? endLine.number - 1 : endLine.number,
  };
}

/**
 * The 1-based line range covered by the editor's main text selection, or `null`
 * when the selection is empty.
 */
export function selectionLineRange(state: EditorState): LineRange | null {
  const { from, to, empty } = state.selection.main;
  if (empty) return null;
  return lineRangeForPositions(state.doc, from, to);
}

/**
 * Reads a non-empty text selection directly from the DOM inside `view.contentDOM`
 * when CodeMirror's own selection state has not yet synced (e.g. WebKit read-only
 * double-click or drag). Returns `'inline-block'` when the user's live DOM
 * selection is inside an inline widget (such as a tangent card) so callers do
 * not fall back to a stale editor selection.
 */
function domSelectionOffsets(view: EditorView): { from: number; to: number } | 'inline-block' | null {
  const selection = view.root instanceof Document ? view.root.getSelection() : window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!view.contentDOM.contains(range.startContainer) || !view.contentDOM.contains(range.endContainer)) return null;
  if (inInlineBlock(range.startContainer) || inInlineBlock(range.endContainer)) return 'inline-block';
  try {
    const a = view.posAtDOM(range.startContainer, range.startOffset);
    const b = view.posAtDOM(range.endContainer, range.endOffset);
    return a === b ? null : { from: Math.min(a, b), to: Math.max(a, b) };
  } catch {
    return null;
  }
}

/**
 * Returns the active non-empty text selection's 1-based line range and exact
 * selected text. In read-only mode the browser's live DOM selection inside
 * `view.contentDOM` is authoritative (avoiding stale WebKit state); in editable
 * mode CodeMirror's state is checked first with DOM selection as fallback.
 */
export function activeTextSelection(view: EditorView): { range: LineRange; text: string } | null {
  const dom = domSelectionOffsets(view);
  if (dom === 'inline-block') return null;

  const fromDom = () => {
    if (!dom) return null;
    const range = lineRangeForPositions(view.state.doc, dom.from, dom.to);
    return range ? { range, text: view.state.sliceDoc(dom.from, dom.to) } : null;
  };
  const fromState = () => {
    const { from, to, empty } = view.state.selection.main;
    if (empty) return null;
    const range = lineRangeForPositions(view.state.doc, from, to);
    return range ? { range, text: view.state.sliceDoc(from, to) } : null;
  };

  if (!view.state.facet(EditorView.editable)) {
    return fromDom() ?? fromState();
  }
  return fromState() ?? fromDom();
}

export interface TextPickingOptions {
  /** When true, ignore pointer selections while the editor is editable (e.g. Edit mode). */
  readOnlyOnly?: boolean;
  /** Called when a primary click inside the editor leaves an empty selection (clearing a highlight). */
  onClear?: () => void;
}

/**
 * Text picked with the pointer picks its lines, as the line numbers do. The pick is made when the pointer is let go,
 * and the window hears that wherever it happens: a drag can end over another column or outside the window, which
 * the editor itself never hears.
 */
export function textPicking(pick: (_range: LineRange) => void, options?: TextPickingOptions): Extension {
  const readOnlyOnly = options?.readOnlyOnly ?? false;
  const onClear = options?.onClear;
  return ViewPlugin.fromClass(
    class {
      private readonly controller = new AbortController();
      /** Whether the pointer made the selection and has not been let go since. */
      private dragging = false;
      /** Where a primary press began inside the code pane, for read-only selection and click-to-clear. */
      private pointerDown: { x: number; y: number } | null = null;

      constructor(private readonly view: EditorView) {
        view.scrollDOM.addEventListener(
          'mousedown',
          (event) => {
            if (event.button !== 0) return;
            if (readOnlyOnly && this.view.state.facet(EditorView.editable)) return;
            if (event.target instanceof Element && event.target.closest('.cm-gutters, .cm-inline-block, .cm-tooltip')) {
              return;
            }
            this.pointerDown = { x: event.clientX, y: event.clientY };
          },
          { signal: this.controller.signal },
        );
        window.addEventListener('mouseup', (event) => this.release(event), { signal: this.controller.signal });
        // A release over another window is never heard.
        window.addEventListener(
          'blur',
          () => {
            this.dragging = false;
            this.pointerDown = null;
          },
          { signal: this.controller.signal },
        );
      }

      update(update: ViewUpdate) {
        if (readOnlyOnly && update.state.facet(EditorView.editable)) {
          this.dragging = false;
          this.pointerDown = null;
          return;
        }
        if (update.selectionSet && update.transactions.some((transaction) => transaction.isUserEvent('select.pointer'))) {
          this.dragging = true;
        }
      }

      destroy() {
        this.controller.abort();
      }

      private release(event: MouseEvent) {
        const down = this.pointerDown;
        this.pointerDown = null;
        if (readOnlyOnly && this.view.state.facet(EditorView.editable)) {
          this.dragging = false;
          return;
        }
        if (this.dragging) {
          this.dragging = false;
          const active = activeTextSelection(this.view);
          if (active) pick(active.range);
          else onClear?.();
          return;
        }
        if (!down) return;
        const moved = Math.hypot(event.clientX - down.x, event.clientY - down.y) >= DRAG_THRESHOLD_PX;
        const active = activeTextSelection(this.view);
        if (event.detail >= 2 || moved) {
          if (active) pick(active.range);
          else onClear?.();
          return;
        }
        if (!active) onClear?.();
      }
    },
  );
}
