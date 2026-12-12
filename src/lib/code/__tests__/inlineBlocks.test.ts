import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { inlineBlocks, setInlineBlocks, type InlineBlock } from '../inlineBlocks';

const DOC = ['one', 'two', 'three', 'four'].join('\n');

const views = new Set<EditorView>();

function openEditor() {
  const onHost = vi.fn<(id: string, element: HTMLElement | null) => void>();
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: DOC, extensions: [inlineBlocks({ onHost })] }),
  });
  views.add(view);
  const blocks = (...next: InlineBlock[]) => view.dispatch({ effects: setInlineBlocks.of(next) });
  /** What the page shows, line by line, with the blocks where they sit. */
  const layout = () =>
    [...view.contentDOM.children].map((child) => (child.classList.contains('cm-inline-block') ? `[${(child as HTMLElement).dataset.inlineId}]` : child.textContent));
  return { view, onHost, blocks, layout };
}

afterEach(() => {
  for (const view of views) view.destroy();
  views.clear();
});

describe('inlineBlocks', () => {
  it('hands the owner an element under the line, and takes it away with the block', () => {
    const { blocks, onHost, layout } = openEditor();

    blocks({ id: 'card', afterLine: 2 });

    expect(layout()).toEqual(['one', 'two', '[card]', 'three', 'four']);
    expect(onHost).toHaveBeenCalledExactlyOnceWith('card', expect.any(HTMLElement));

    blocks();

    expect(layout()).toEqual(['one', 'two', 'three', 'four']);
    expect(onHost).toHaveBeenLastCalledWith('card', null);
  });

  it('moves a block without rebuilding its element', () => {
    const { blocks, onHost, layout } = openEditor();
    blocks({ id: 'card', afterLine: 1 });
    const element = onHost.mock.calls[0]?.[1];

    blocks({ id: 'card', afterLine: 3 });

    expect(layout()).toEqual(['one', 'two', 'three', '[card]', 'four']);
    expect(onHost).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[data-inline-id="card"]')).toBe(element);
  });

  it('places a block past the end of the file under the last line, and several in order', () => {
    const { blocks, layout } = openEditor();

    blocks({ id: 'late', afterLine: 99 }, { id: 'early', afterLine: 1 });

    expect(layout()).toEqual(['one', '[early]', 'two', 'three', 'four', '[late]']);
  });
});
