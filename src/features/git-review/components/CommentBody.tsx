import { useMemo } from 'react';

import { TiptapViewer } from '@/components/TiptapEditor';
import type { ChatFigure } from '@/components/TiptapEditor/extensions/chatImage';
import { cn } from '@/lib/utils';

import { kindLabel, type CommentKind } from '../model/discussions';
import { prepareMarkdown } from '../model/forgeMarkdown';

/**
 * Pictures a comment may show: none. The viewer loads whatever address a Markdown image names unless it is given
 * its pictures, and a comment can be a model's draft made from a repository's own text, so an address in it
 * (`![](https://host/?secret)`) must not be fetched. One array, so the viewer is not told of a new one each render.
 */
const NO_PICTURES: readonly ChatFigure[] = [];

const KIND_TONES: Record<string, string> = {
  must_fix: 'bg-danger-muted text-danger-fg',
  question: 'bg-accent-muted text-accent',
  nit: 'bg-surface-sunken text-text-muted',
  praise: 'bg-success-muted text-success-fg',
};

/** What kind a comment is, as a tinted tile whose words say it when the tint cannot. */
export function KindChip({ kind, className }: { kind: CommentKind; className?: string }) {
  return (
    <span
      className={cn(
        'inline-flex h-4 shrink-0 items-center rounded-[4px] px-1.5 text-[10px] font-semibold uppercase leading-none tracking-wide',
        KIND_TONES[kind] ?? 'bg-surface-raised text-text-secondary',
        className,
      )}
    >
      {kindLabel(kind)}
    </span>
  );
}

export interface CommentBodyProps {
  body: string;
  suggestion: string | null;
  /** The change request's address, which a relative link in the comment resolves against; without one such a link is only words. */
  webUrl?: string | null;
}

/**
 * A comment's words, drawn as chat draws a message (Markdown, with raw HTML
 * left out by the renderer), and the change it suggests if it carries one.
 * An empty suggestion is the reader asking for the lines to go.
 *
 * Whoever wrote the words, they are untrusted: a model's draft is shaped by
 * the code and the host's text it read, and a host's comment by a stranger.
 * They are prepared as the host's own text is (pictures become links, a link
 * that must not be followed is its words), and the viewer is given no pictures,
 * so what the preparation misses still loads nothing.
 */
export function CommentBody({ body, suggestion, webUrl = null }: CommentBodyProps) {
  const text = useMemo(() => prepareMarkdown(body, webUrl, 'links').text, [body, webUrl]);
  if (text === '' && suggestion === null) return null;
  return (
    <div className="min-w-0 font-sans text-ui leading-relaxed text-text-primary wrap-break-word">
      {text !== '' && <TiptapViewer content={text} diagrams={false} images={NO_PICTURES} />}
      {suggestion !== null && (
        <figure className="mt-2 overflow-hidden rounded-md border border-border-subtle">
          <figcaption className="border-b border-border-subtle bg-surface-sunken px-2 py-1 text-xs text-text-muted">
            Suggested change
          </figcaption>
          {suggestion === '' ? (
            <p className="px-2 py-1.5 text-xs text-text-secondary">Remove these lines.</p>
          ) : (
            <pre className="overflow-x-auto bg-success-muted/40 px-2 py-1.5 font-mono text-xs text-text-primary">{suggestion}</pre>
          )}
        </figure>
      )}
    </div>
  );
}
