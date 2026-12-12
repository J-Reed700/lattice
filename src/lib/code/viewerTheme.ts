import { EditorView } from '@codemirror/view';

import './code.css';

/**
 * How a read-only code view looks, drawn from the shared `--code-*` palette
 * (code.css): the mono face at reading size, line numbers that are quiet and
 * clickable, bracket pairs that light while the reader is in the code, and the
 * surfaces and match colors of the find bar. The fold rules style the
 * `cm-fold-marker` element that a view's `foldGutter({ markerDOM })` draws; a
 * view without folding never matches them.
 */
export const viewerTheme = EditorView.theme({
  '&': {
    height: '100%',
    color: 'var(--code-fg)',
    backgroundColor: 'var(--code-bg)',
    fontSize: '12.5px',
    fontFamily: 'var(--font-mono, "JetBrains Mono Variable", "JetBrains Mono", ui-monospace, SFMono-Regular, monospace)',
  },
  '.cm-scroller': { lineHeight: '1.65', fontFamily: 'inherit' },
  '.cm-content': { padding: '10px 0 40vh' },
  '.cm-line': { padding: '0 16px 0 10px' },
  '.cm-gutters': {
    color: 'var(--code-gutter-fg)',
    backgroundColor: 'var(--code-bg)',
    border: 'none',
    cursor: 'pointer',
    userSelect: 'none',
  },
  '.cm-lineNumbers .cm-gutterElement': { padding: '0 4px 0 14px', minWidth: '40px', textAlign: 'right' },
  '.cm-selectionBackground, ::selection': { backgroundColor: 'var(--code-selection) !important' },
  '&.cm-focused': { outline: 'none' },

  // Fold chevrons sit just right of the numbers: shown on hover, or while folded.
  '.cm-foldGutter .cm-gutterElement': { display: 'flex', alignItems: 'center', justifyContent: 'center', width: '16px' },
  '.cm-fold-marker': {
    display: 'flex',
    color: 'var(--code-gutter-fg)',
    opacity: '0',
    transition: 'opacity var(--duration-fast) var(--ease-out)',
  },
  '.cm-gutters:hover .cm-fold-marker, .cm-fold-marker-closed': { opacity: '1' },
  '.cm-fold-marker:hover': { color: 'var(--code-fg)' },
  '.cm-foldPlaceholder': {
    margin: '0 4px',
    padding: '0 6px',
    border: 'none',
    borderRadius: '4px',
    color: 'var(--code-gutter-fg)',
    backgroundColor: 'hsl(var(--text-primary) / 0.07)',
    fontFamily: 'var(--font-sans)',
    cursor: 'pointer',
  },
  '.cm-foldPlaceholder:hover': { color: 'var(--code-fg)', backgroundColor: 'hsl(var(--text-primary) / 0.12)' },

  // Bracket pairs light only while the reader is in the code, as in CodeMirror.
  '&.cm-focused .cm-matchingBracket': {
    backgroundColor: 'var(--code-match-bg)',
    outline: '1px solid hsl(var(--accent) / 0.45)',
    borderRadius: '2px',
  },
  '&.cm-focused .cm-nonmatchingBracket': { color: 'var(--code-invalid)' },

  '.cm-panels': { color: 'var(--code-fg)', backgroundColor: 'var(--code-bg)' },
  '.cm-panels-top': { borderBottom: '1px solid var(--code-divider)' },
  '.cm-searchMatch': { backgroundColor: 'hsl(var(--highlight))', borderRadius: '2px' },
  '.cm-searchMatch-selected': {
    backgroundColor: 'hsl(var(--highlight))',
    outline: '1.5px solid hsl(var(--warning))',
  },
});
