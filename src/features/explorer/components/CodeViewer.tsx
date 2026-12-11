import { useEffect, useLayoutEffect, useRef } from 'react';

import { bracketMatching, codeFolding, foldGutter, foldKeymap } from '@codemirror/language';
import { openSearchPanel } from '@codemirror/search';
import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, keymap } from '@codemirror/view';

import type { ExplorerLineRange } from '@/features/explorer/stores/explorerStore';
import { findPanel } from '@/lib/code/findPanel';
import { codeHighlighting } from '@/lib/code/highlight';
import { icon, icons } from '@/lib/code/icons';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { lineSelection, setLineSelection } from '@/lib/code/lineSelection';
import { rangeHighlight, revealLines, setRangeHighlight } from '@/lib/code/rangeHighlight';
import { viewerTheme } from '@/lib/code/viewerTheme';

export interface CodeViewerProps {
  path: string;
  text: string;
  /** The backend's language name for the file (`rust`, `tsx`, …), used when the path alone does not say. */
  language: string | null;
  /** Lines the reader picked in the gutter. */
  selection: ExplorerLineRange | null;
  /** Lines an answer pointed at; scrolled to whenever `highlightNonce` changes. */
  highlight: ExplorerLineRange | null;
  highlightNonce: number | null;
  onSelectLines: (_range: ExplorerLineRange | null) => void;
}

function foldMarker(open: boolean): HTMLElement {
  const marker = document.createElement('span');
  marker.className = open ? 'cm-fold-marker' : 'cm-fold-marker cm-fold-marker-closed';
  marker.title = open ? 'Fold' : 'Unfold';
  marker.append(icon(open ? icons.chevronDown : icons.chevronRight, 12, 2.25));
  return marker;
}

/** Folding by the language's structure, with chevrons beside the numbers. */
const folding: Extension = [
  codeFolding(),
  foldGutter({ markerDOM: foldMarker }),
  keymap.of(foldKeymap),
];

/** Whether a key press belongs to something else: a field being typed in, or a dialog. */
const ownedElsewhere = (target: EventTarget | null) =>
  target instanceof Element && Boolean(target.closest('input, textarea, select, [contenteditable="true"], [role="dialog"]'));

/**
 * The read-only file view: CodeMirror with line numbers, gutter selection,
 * the lines an answer points at, folding, bracket matching and ⌘F search.
 * The grammar loads on first use and colors the text in place.
 */
export function CodeViewer({ path, text, language, selection, highlight, highlightNonce, onSelectLines }: CodeViewerProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  // The gutter reads the latest callback without rebuilding the editor.
  const onSelectRef = useRef(onSelectLines);
  useLayoutEffect(() => {
    onSelectRef.current = onSelectLines;
  });

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const codeLanguage = resolveLanguage(path, language);
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineSelection({ onSelect: (range) => onSelectRef.current(range), className: 'cm-explorer-selected' }),
          folding,
          languageSlot(codeLanguage),
          codeHighlighting,
          bracketMatching(),
          findPanel(),
          viewerTheme,
          rangeHighlight({ className: 'cm-explorer-highlight' }),
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          // Focusable, so ⌘F and the fold keys reach it after a click.
          EditorView.contentAttributes.of({ 'aria-label': `Contents of ${path}`, tabindex: '0' }),
        ],
      }),
    });
    viewRef.current = view;
    fillLanguageSlot(view, codeLanguage, () => viewRef.current === view);
    return () => {
      view.destroy();
      viewRef.current = null;
    };
  }, [language, path, text]);

  useEffect(() => {
    viewRef.current?.dispatch({ effects: [setLineSelection.of(selection), setRangeHighlight.of(highlight)] });
  }, [selection, highlight, path, text]);

  // Scroll to a reference each time one is revealed, even the same one twice,
  // opening any fold that hides it.
  useEffect(() => {
    const view = viewRef.current;
    if (!view || !highlight || highlightNonce === null) return;
    revealLines(view, highlight);
  }, [highlightNonce, highlight, path, text]);

  // ⌘F finds in the open file from anywhere on the page, unless the reader
  // is typing somewhere else (the chat composer) or working in a dialog.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const view = viewRef.current;
      if (!view || event.defaultPrevented || event.altKey || event.shiftKey) return;
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 'f' || ownedElsewhere(event.target)) return;
      event.preventDefault();
      openSearchPanel(view);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  return <div ref={hostRef} className="explorer-code h-full min-h-0 overflow-hidden" />;
}
