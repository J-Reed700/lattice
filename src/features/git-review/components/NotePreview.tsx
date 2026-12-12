import { useEffect } from 'react';

import { createPortal } from 'react-dom';

export interface NotePreviewProps {
  text: string;
  /** Where the marker it is about is, on screen. */
  rect: DOMRect;
  /** The pointer left, or the code scrolled: the preview has nothing to point at. */
  onDismiss: () => void;
}

/**
 * What a gutter marker says of its discussion or tangent, shown beside it
 * while the pointer is on it (design §12.12): the first words of the thread,
 * so the reader can tell what is there without opening it. It sits outside the
 * editor, which clips whatever overflows its gutter.
 */
export function NotePreview({ text, rect, onDismiss }: NotePreviewProps) {
  // The code moving under a still pointer leaves the marker somewhere else.
  useEffect(() => {
    window.addEventListener('scroll', onDismiss, { capture: true, passive: true });
    return () => window.removeEventListener('scroll', onDismiss, { capture: true });
  }, [onDismiss]);

  return createPortal(
    <div role="tooltip" className="review-note-preview" style={{ left: rect.right + 8, top: rect.top }}>
      {text.split('\n').map((line, index) => (
        <p key={`${index}:${line}`}>{line}</p>
      ))}
    </div>,
    document.body,
  );
}
