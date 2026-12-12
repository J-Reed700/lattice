import { useLayoutEffect, useRef } from 'react';

import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';

import { excerptExtensions } from '@/lib/code/excerpt';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot } from '@/lib/code/languageSlot';
import { cn } from '@/lib/utils';

export interface CodeExcerptProps {
  /** The file the lines are from; its name picks the colours. */
  path: string;
  /** The lines, as they read. */
  text: string;
  /** The number the first line carries in the file. */
  startLine: number;
  /** The backend's name for the language, when the path alone does not say. */
  language?: string | null;
  className?: string;
}

/**
 * A quotation of code: a few lines of a file with the numbers they have there,
 * coloured as the file view colours them. Read-only, and sized by its lines:
 * the owner caps the height, and it scrolls inside the cap.
 */
export function CodeExcerpt({ path, text, startLine, language = null, className }: CodeExcerptProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const lineCount = text.split(/\r\n|\r|\n/).length;
  const endLine = startLine + lineCount - 1;
  const label = lineCount === 1 ? `Line ${startLine} of ${path}` : `Lines ${startLine} to ${endLine} of ${path}`;

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const codeLanguage = resolveLanguage(path, language);
    const view = new EditorView({
      parent: host,
      state: EditorState.create({ doc: text, extensions: excerptExtensions({ startLine, label, language: codeLanguage }) }),
    });
    fillLanguageSlot(view, codeLanguage, () => view.dom.isConnected);
    return () => view.destroy();
  }, [label, language, path, startLine, text]);

  return <div ref={hostRef} className={cn('code-excerpt overflow-hidden rounded-md border border-border-subtle bg-surface-sunken/60', className)} />;
}
