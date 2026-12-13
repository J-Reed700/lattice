import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react';

import { EditorState } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';
import { FileText, X } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import type * as Wire from '@/lib/bindings';
import { codeHighlighting } from '@/lib/code/highlight';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { rangeHighlight, revealLines, setRangeHighlight } from '@/lib/code/rangeHighlight';
import { viewerTheme } from '@/lib/code/viewerTheme';

import { useReferenceText } from '../api/chat';
import { referenceTitle, type ReferenceRequest } from '../model/reference';
import { useReviewViewStore } from '../stores/reviewViewStore';


import './reference.css';

interface ReferenceViewerProps {
  path: string;
  text: string;
  lines: Wire.LinesDto | null;
  /** Changes on each click, so a second click on the same lines scrolls to them again. */
  nonce: number;
}

/** The text read-only, numbered and coloured, with the referenced lines marked and scrolled to. */
function ReferenceViewer({ path, text, lines, nonce }: ReferenceViewerProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const language = resolveLanguage(path);
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers(),
          languageSlot(language),
          codeHighlighting,
          viewerTheme,
          rangeHighlight({ className: 'cm-review-reference' }),
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          // Focusable, so the keys that scroll a document reach it after a click.
          EditorView.contentAttributes.of({ 'aria-label': `Contents of ${path}`, tabindex: '0' }),
        ],
      }),
    });
    viewRef.current = view;
    fillLanguageSlot(view, language, () => viewRef.current === view);
    return () => {
      view.destroy();
      viewRef.current = null;
    };
  }, [path, text]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const range = lines && { startLine: Math.min(lines.first, lines.last), endLine: Math.max(lines.first, lines.last) };
    view.dispatch({ effects: setRangeHighlight.of(range) });
    if (range) revealLines(view, range);
  }, [lines, nonce, path, text]);

  return <div ref={hostRef} className="review-reference-code h-full min-h-0 overflow-hidden" />;
}

export interface ReferenceColumnProps {
  request: ReferenceRequest;
  reviewId: string;
  /** The repository's folder, which a file "on disk" is read from. */
  root: string | null;
  onClose: () => void;
}

/**
 * A version of a file the chat pointed at that the strip has no column for
 * (design §10.7): another round's side, the file at a commit, or the file as
 * the folder holds it. Read-only, beside the strip, closed with its ✕.
 */
export function ReferenceColumn({ request, reviewId, root, onClose }: ReferenceColumnProps) {
  const options = useReviewViewStore((state) => state.diffOptions);
  const text = useReferenceText(request.source, { reviewId, root, options });
  const title = referenceTitle(request.source);

  let body: ReactNode;
  if (text.status === 'loading') {
    body = <p role="status" className="px-4 py-6 text-sm text-text-muted">Reading the file…</p>;
  } else if (text.status === 'error') {
    body = <p role="alert" className="px-4 py-6 text-sm text-text-secondary">{text.message}</p>;
  } else if (text.text === null) {
    body = <p className="px-4 py-6 text-sm text-text-secondary">{text.message}</p>;
  } else {
    body = <ReferenceViewer path={request.source.path} text={text.text} lines={request.lines} nonce={request.nonce} />;
  }

  return (
    <section
      aria-label={title}
      className="flex h-full w-[min(44%,560px)] min-w-[320px] shrink-0 flex-col border-l border-border-subtle bg-bg"
    >
      <header className="flex h-9 shrink-0 items-center gap-2 border-b border-border-subtle bg-surface pl-3 pr-1.5">
        <FileText className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <span className="min-w-0 flex-1 truncate text-[13px] text-text-primary" title={request.source.path}>
          {title}
        </span>
        <span className="shrink-0 text-[11px] text-text-muted">Read-only</span>
        <IconButton label="Close this column" onClick={onClose}>
          <X />
        </IconButton>
      </header>
      <div className="min-h-0 flex-1">{body}</div>
    </section>
  );
}
