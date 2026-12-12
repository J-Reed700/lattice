import { EditorView } from '@codemirror/view';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { editingExtension } from '@/features/file-edit';

import { CodeViewer, type CodeViewerProps } from '../CodeViewer';

const SOURCE = ['fn main() {', '    run();', '}'].join('\n');

function showViewer(props: Partial<CodeViewerProps> = {}) {
  const base: CodeViewerProps = {
    path: 'src/main.rs',
    text: SOURCE,
    language: 'rust',
    selection: null,
    highlight: null,
    highlightNonce: null,
    onSelectLines: vi.fn(),
    ...props,
  };
  const rendered = render(<CodeViewer {...base} />);
  return { rerender: (next: Partial<CodeViewerProps>) => rendered.rerender(<CodeViewer {...base} {...next} />) };
}

const editor = () => document.querySelector<HTMLElement>('.cm-editor')!;
const view = () => EditorView.findFromDOM(editor())!;
const edits = () => editingExtension({ onSave: vi.fn(), onChange: vi.fn() });

describe('CodeViewer, edited', () => {
  it('is read-only without an editor', () => {
    showViewer();

    expect(view().state.readOnly).toBe(true);
    expect(document.querySelector('.cm-content')).toHaveAttribute('contenteditable', 'false');
  });

  it('is editable with one, from the start', () => {
    showViewer({ editing: edits() });

    expect(view().state.readOnly).toBe(false);
    expect(document.querySelector('.cm-content')).toHaveAttribute('contenteditable', 'true');
  });

  it('becomes an editor and a viewer again in place, keeping the same view', () => {
    const onChange = vi.fn();
    const { rerender } = showViewer();
    const mounted = editor();

    rerender({ editing: editingExtension({ onSave: vi.fn(), onChange }) });
    expect(editor()).toBe(mounted);
    expect(view().state.readOnly).toBe(false);
    view().dispatch({ changes: { from: 0, insert: '// edited\n' } });
    expect(onChange).toHaveBeenLastCalledWith(`// edited\n${SOURCE}`);

    rerender({ editing: null });
    expect(editor()).toBe(mounted);
    expect(view().state.readOnly).toBe(true);
  });

  it('shows the file\'s text again, and not what was typed, once editing ends', () => {
    const { rerender } = showViewer({ editing: edits() });
    view().dispatch({ changes: { from: 0, insert: '// discarded\n' } });

    rerender({ editing: null });

    expect(view().state.doc.toString()).toBe(SOURCE);
    expect(view().state.readOnly).toBe(true);
  });

  it('starts a viewer built again for a new text with the editor it had', () => {
    const extension = edits();
    const { rerender } = showViewer({ editing: extension });
    const before = editor();

    rerender({ editing: extension, text: 'fn other() {}' });

    expect(editor()).not.toBe(before);
    expect(view().state.doc.toString()).toBe('fn other() {}');
    expect(view().state.readOnly).toBe(false);
  });

  it('keeps the same view when the text it is given is what it already holds, as when a saved file is read back', () => {
    const { rerender } = showViewer({ editing: edits() });
    const before = editor();
    view().dispatch({ changes: { from: 0, insert: '// saved\n' } });
    const saved = `// saved\n${SOURCE}`;

    rerender({ editing: null, text: saved });

    expect(editor()).toBe(before);
    expect(view().state.doc.toString()).toBe(saved);
    expect(view().state.readOnly).toBe(true);
  });

  it('finds with ⌘F from inside the editor, where it would otherwise be left to the field typed in', () => {
    showViewer({ editing: edits() });

    fireEvent.keyDown(document.querySelector('.cm-content')!, { key: 'f', metaKey: true });

    expect(screen.getByRole('search')).toBeInTheDocument();
  });

  it('still leaves ⌘F to a field elsewhere while editing', () => {
    showViewer({ editing: edits() });
    const composer = document.body.appendChild(document.createElement('textarea'));

    fireEvent.keyDown(composer, { key: 'f', metaKey: true });

    expect(screen.queryByRole('search')).toBeNull();
    composer.remove();
  });
});
