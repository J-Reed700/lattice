import { TiptapViewer } from '@/components/TiptapEditor';
import { cn } from '@/lib/utils';

import { kindLabel, type CommentKind } from '../model/discussions';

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

/**
 * Pictures a comment may show: none. The viewer loads whatever address a Markdown image names unless it is given
 * its pictures, and a comment can be a model's draft made from a repository's own text, so an address in it
 * (`![](https://host/?secret)`) must not be fetched. One array, so the viewer is not told of a new one each render.
 */
const NO_IMAGES: readonly never[] = [];

/**
 * A comment's words, drawn as chat draws a message (Markdown, with raw HTML
 * left out by the renderer, and no picture loaded from an address in it), and
 * the change it suggests if it carries one. An empty suggestion is the reader
 * asking for the lines to go.
 */
export function CommentBody({ body, suggestion }: { body: string; suggestion: string | null }) {
  return (
    <div className="min-w-0 font-sans text-ui leading-relaxed text-text-primary wrap-break-word">
      <TiptapViewer content={body} diagrams={false} images={NO_IMAGES} />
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
