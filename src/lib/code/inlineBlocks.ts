import { StateEffect, StateField, type Extension, type Text } from '@codemirror/state';
import { Decoration, EditorView, WidgetType, type DecorationSet } from '@codemirror/view';

/** A block of the owner's own content shown under a line of the file. */
export interface InlineBlock {
  id: string;
  /** The line the block sits under, 1-based. Past the end of the document means the last line. */
  afterLine: number;
}

/** Sets the blocks, replacing those there were. */
export const setInlineBlocks = StateEffect.define<readonly InlineBlock[]>();

export interface InlineBlocksOptions {
  /**
   * The element of a block when the editor draws it, and `null` when it takes
   * it away. The owner puts the block's content in the element (a React portal
   * does) and removes it when told the element is gone. The editor measures the
   * element's height itself, as the content grows or shrinks.
   */
  onHost: (id: string, element: HTMLElement | null) => void;
}

const blocksField = StateField.define<readonly InlineBlock[]>({
  create: () => [],
  update(blocks, transaction) {
    let next = blocks;
    for (const effect of transaction.effects) {
      if (effect.is(setInlineBlocks)) next = effect.value;
    }
    return next;
  },
});

/**
 * What watches each block's size. Two widgets with the same id share one
 * element, and the editor hands that element, not the widget that made it, to
 * the one that takes it away.
 */
const observers = new WeakMap<HTMLElement, ResizeObserver>();

/** One block's element. Two widgets with the same id are the same element, so a block that moves is not rebuilt. */
class BlockWidget extends WidgetType {
  constructor(
    private readonly id: string,
    private readonly onHost: InlineBlocksOptions['onHost'],
  ) {
    super();
  }

  eq(other: WidgetType): boolean {
    return other instanceof BlockWidget && other.id === this.id;
  }

  toDOM(view: EditorView): HTMLElement {
    const element = document.createElement('div');
    element.className = 'cm-inline-block';
    element.dataset.inlineId = this.id;
    if (typeof ResizeObserver !== 'undefined') {
      const observer = new ResizeObserver(() => view.requestMeasure());
      observer.observe(element);
      observers.set(element, observer);
    }
    this.onHost(this.id, element);
    return element;
  }

  destroy(element: HTMLElement): void {
    observers.get(element)?.disconnect();
    observers.delete(element);
    this.onHost(this.id, null);
  }

  /** Until its content has laid out, a block is about a card tall. */
  get estimatedHeight(): number {
    return 200;
  }

  /** What is typed or pressed inside belongs to the content, not the editor. */
  ignoreEvent(): boolean {
    return true;
  }
}

function decorationsFor(doc: Text, blocks: readonly InlineBlock[], onHost: InlineBlocksOptions['onHost']): DecorationSet {
  return Decoration.set(
    blocks.map((block) => {
      const line = doc.line(Math.min(Math.max(1, block.afterLine), doc.lines));
      return Decoration.widget({ widget: new BlockWidget(block.id, onHost), block: true, side: 1 }).range(line.to);
    }),
    true,
  );
}

const theme = EditorView.baseTheme({
  // A formatting context of its own, so the margins of what is inside count in the block's height, which the editor measures.
  '.cm-inline-block': { display: 'flow-root', whiteSpace: 'normal', fontFamily: 'var(--font-sans)', lineHeight: '1.5' },
});

/**
 * Content under lines of a read-only file. Each block is an element the editor
 * lays out between two lines, scrolls with the text and keeps through edits to
 * its position; what goes in it is the owner's. Set the blocks with
 * `setInlineBlocks`.
 */
export function inlineBlocks({ onHost }: InlineBlocksOptions): Extension {
  return [
    blocksField,
    theme,
    EditorView.decorations.compute([blocksField, 'doc'], (state) => decorationsFor(state.doc, state.field(blocksField), onHost)),
  ];
}
