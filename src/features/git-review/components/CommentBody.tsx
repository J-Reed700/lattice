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
 * A comment's words, drawn as chat draws a message (Markdown, with raw HTML
 * left out by the renderer), and the change it suggests if it carries one.
 * An empty suggestion is the reader asking for the lines to go.
 */
export function CommentBody({ body, suggestion }: { body: string; suggestion: string | null }) {
  return (
    <div className="min-w-0 font-sans text-ui leading-relaxed text-text-primary wrap-break-word">
      <TiptapViewer content={body} diagrams={false} />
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
