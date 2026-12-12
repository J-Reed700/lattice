import { EditorState } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';
import { fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { gutterMarks, gutterMarksOf, setGutterMarks, type GutterMark } from '../gutterMarks';
import { icons } from '../icons';

const DOC = ['one', 'two', 'three', 'four', 'five'].join('\n');

const views = new Set<EditorView>();

function openEditor() {
  const onPress = vi.fn();
  const view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: DOC, extensions: [gutterMarks({ onPress, shape: icons.gitBranch }), lineNumbers()] }),
  });
  views.add(view);
  const marks = (...next: GutterMark[]) => view.dispatch({ effects: setGutterMarks.of(next) });
  const buttons = () => [...view.dom.querySelectorAll<HTMLButtonElement>('button.cm-gutter-mark')];
  return { view, onPress, marks, buttons };
}

afterEach(() => {
  for (const view of views) view.destroy();
  views.clear();
});

describe('gutterMarks', () => {
  it('draws a button for each mark, named for what it marks', () => {
    const { marks, buttons } = openEditor();

    marks({ id: 't1', line: 2, label: 'Tangent: why is this here?' }, { id: 't2', line: 4, label: 'Tangent: what does it return?' });

    expect(buttons().map((button) => button.getAttribute('aria-label'))).toEqual([
      'Tangent: why is this here?',
      'Tangent: what does it return?',
    ]);
    expect(buttons().map((button) => button.dataset.markId)).toEqual(['t1', 't2']);
  });

  it('reports a pressed mark by its id', () => {
    const { marks, buttons, onPress } = openEditor();
    marks({ id: 't1', line: 2, label: 'First' }, { id: 't2', line: 4, label: 'Second' });

    fireEvent.click(buttons()[1]!);

    expect(onPress).toHaveBeenCalledExactlyOnceWith('t2');
  });

  it('puts every mark of a line on that line, and an unknown line on the last', () => {
    const { marks, buttons, view } = openEditor();

    marks({ id: 'a', line: 3, label: 'A' }, { id: 'b', line: 3, label: 'B' }, { id: 'c', line: 99, label: 'C' });

    const elements = [...view.dom.querySelectorAll('.cm-annotation-gutter .cm-gutterElement')].filter((element) =>
      element.querySelector('button.cm-gutter-mark'),
    );
    expect(elements.map((element) => element.querySelectorAll('button').length)).toEqual([2, 1]);
    expect(buttons()).toHaveLength(3);
  });

  it('shows pressed and muted marks as such', () => {
    const { marks, buttons } = openEditor();

    marks({ id: 'a', line: 1, label: 'A', pressed: true }, { id: 'b', line: 2, label: 'B', muted: true });

    const [open, muted] = buttons();
    expect(open?.getAttribute('aria-pressed')).toBe('true');
    expect(muted?.getAttribute('aria-pressed')).toBe('false');
    expect(muted?.dataset.muted).toBe('true');
  });

  it('takes the marks away when they are cleared, and keeps its width', () => {
    const { marks, buttons, view } = openEditor();
    marks({ id: 'a', line: 1, label: 'A' });
    expect(buttons()).toHaveLength(1);

    marks();

    expect(gutterMarksOf(view.state)).toEqual([]);
    expect(view.dom.querySelectorAll('button.cm-gutter-mark')).toHaveLength(0);
    // The column stays, so the text does not move when a mark arrives.
    expect(view.dom.querySelector('.cm-annotation-gutter')).not.toBeNull();
  });
});
