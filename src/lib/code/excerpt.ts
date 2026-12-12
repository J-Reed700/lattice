import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';

import { codeHighlighting } from './highlight';
import { languageSlot } from './languageSlot';

import type { CodeLanguage } from './languages';

import './code.css';

/**
 * How a quotation of code looks: a few lines of a file with their own line
 * numbers, in the shared palette, small enough to sit inside a card. Long lines
 * wrap, so a card never scrolls sideways.
 */
export const excerptTheme = EditorView.theme({
  '&': {
    color: 'var(--code-fg)',
    backgroundColor: 'transparent',
    fontSize: '12px',
    fontFamily: 'var(--font-mono, "JetBrains Mono Variable", "JetBrains Mono", ui-monospace, SFMono-Regular, monospace)',
  },
  '.cm-scroller': { lineHeight: '1.6', fontFamily: 'inherit', overflow: 'auto' },
  '.cm-content': { padding: '6px 0' },
  '.cm-line': { padding: '0 12px 0 8px' },
  '.cm-gutters': {
    color: 'var(--code-gutter-fg)',
    backgroundColor: 'transparent',
    border: 'none',
    userSelect: 'none',
  },
  '.cm-lineNumbers .cm-gutterElement': { padding: '0 4px 0 10px', minWidth: '32px', textAlign: 'right' },
  '.cm-selectionBackground, ::selection': { backgroundColor: 'var(--code-selection) !important' },
  '&.cm-focused': { outline: 'none' },
});

export interface ExcerptOptions {
  /** The number the first line carries in the file. */
  startLine: number;
  /** What the lines are called to a screen reader. */
  label: string;
  language: CodeLanguage | null;
}

/** The extensions of a read-only quotation. */
export function excerptExtensions({ startLine, label, language }: ExcerptOptions): Extension[] {
  return [
    lineNumbers({ formatNumber: (line) => String(line + startLine - 1) }),
    languageSlot(language),
    codeHighlighting,
    excerptTheme,
    EditorView.lineWrapping,
    EditorState.readOnly.of(true),
    EditorView.editable.of(false),
    EditorView.contentAttributes.of({ 'aria-label': label, tabindex: '0' }),
  ];
}
