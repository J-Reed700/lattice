import { language } from '@codemirror/language';
import { EditorView } from '@codemirror/view';
import { render, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { CodeExcerpt } from '../CodeExcerpt';

const TEXT = ['fn main() {', '    run();', '}'].join('\n');

const editor = () => document.querySelector<HTMLElement>('.cm-editor')!;
const numbers = () => [...document.querySelectorAll('.cm-lineNumbers .cm-gutterElement:not([style*="visibility"])')].map((element) => element.textContent).filter(Boolean);

describe('CodeExcerpt', () => {
  it('shows the lines with the numbers they have in the file', () => {
    render(<CodeExcerpt path="src/app.rs" text={TEXT} startLine={40} />);

    expect(document.querySelector('.cm-content')).toHaveTextContent('fn main() {');
    expect(numbers()).toEqual(['40', '41', '42']);
  });

  it('is named for its lines and cannot be edited', () => {
    render(<CodeExcerpt path="src/app.rs" text={TEXT} startLine={40} />);

    const content = document.querySelector('.cm-content')!;
    expect(content).toHaveAttribute('aria-label', 'Lines 40 to 42 of src/app.rs');
    expect(content).toHaveAttribute('contenteditable', 'false');
  });

  it('names a single line as a line', () => {
    render(<CodeExcerpt path="a.ts" text="const a = 1;" startLine={7} />);

    expect(document.querySelector('.cm-content')).toHaveAttribute('aria-label', 'Line 7 of a.ts');
  });

  it('colours the text in place once the grammar loads', async () => {
    render(<CodeExcerpt path="src/app.rs" text={TEXT} startLine={1} />);
    const mounted = editor();

    await waitFor(() => expect(EditorView.findFromDOM(editor())!.state.facet(language)?.name).toBe('rust'));
    expect(editor()).toBe(mounted);
  });

  it('shows plain text for a file it has no grammar for', () => {
    render(<CodeExcerpt path="notes.unknown" text="just words" startLine={1} />);

    expect(document.querySelector('.cm-content')).toHaveTextContent('just words');
    expect(EditorView.findFromDOM(editor())!.state.facet(language)).toBeNull();
  });
});
