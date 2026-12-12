import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it } from 'vitest';

import { lineTooltip, setTooltipLine } from '../lineTooltip';

const DOC = ['one', 'two', 'three'].join('\n');

const views = new Set<EditorView>();

function openEditor() {
  const host = document.createElement('div');
  host.textContent = 'actions';
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: DOC, extensions: [lineTooltip(host)] }),
  });
  views.add(view);
  return { view, host, show: (line: number | null) => view.dispatch({ effects: setTooltipLine.of(line) }) };
}

afterEach(() => {
  for (const view of views) view.destroy();
  views.clear();
});

describe('lineTooltip', () => {
  it('shows the owner\'s element under a line and removes it when cleared', () => {
    const { host, show } = openEditor();
    expect(document.body.contains(host)).toBe(false);

    show(2);
    expect(document.body.contains(host)).toBe(true);
    expect(host.classList.contains('cm-tooltip')).toBe(true);

    show(null);
    expect(document.body.contains(host)).toBe(false);
  });

  it('keeps the same element when the line moves', () => {
    const { host, show } = openEditor();

    show(1);
    show(3);

    expect(document.body.contains(host)).toBe(true);
    expect(document.querySelectorAll('.cm-line-tooltip')).toHaveLength(1);
  });

  it('takes a line past the end of the file as the last line', () => {
    const { host, show } = openEditor();

    show(99);

    expect(document.body.contains(host)).toBe(true);
  });
});
